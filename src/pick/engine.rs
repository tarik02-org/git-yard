//! Background work for the picker: discovery and listing, fetches, and
//! forge queries on bounded pools, reported as events.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Sender, bounded, unbounded};
use serde::{Deserialize, Serialize};

use crate::core::config::Config;
use crate::core::ids::{RepoKey, now};
use crate::fs::walk::{FoundRepo, normalize_roots, walk};
use crate::git::fetch::{self as fetching, fetched_within};
use crate::git::open::Registry;
use crate::git::process::Supervisor;
use crate::git::remote::{Forge, project_forge};

use super::clone;
use super::forge::{self, Details, Requests};
use super::listing::{Listing, Project, list_project};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    Listed(Listing),
    ListFailed {
        repo: RepoKey,
        error: String,
    },
    DiscoveryDone {
        projects: usize,
    },
    /// A fetch finished; a fresh `Listed` follows on success.
    Fetched {
        repo: RepoKey,
        error: Option<String>,
    },
    /// Open requests of the upstream `identity` names.
    Requests {
        identity: String,
        result: Result<Requests, String>,
    },
    Details {
        identity: String,
        number: u64,
        result: Result<Details, String>,
    },
    /// A clone finished: where it went, after the `Listed` of it.
    Cloned {
        identity: String,
        result: Result<PathBuf, String>,
    },
}

enum Query {
    Requests {
        identity: String,
        forge: Forge,
        /// Main worktree and repository, for a project on this machine.
        at: Option<(PathBuf, RepoKey)>,
    },
    Details {
        identity: String,
        forge: Forge,
        number: u64,
    },
}

struct Shared {
    sink: Box<dyn Fn(Event) + Send + Sync>,
    config: Arc<Config>,
    roots: Vec<PathBuf>,
    registry: Arc<Registry>,
    supervisor: Arc<Supervisor>,
}

impl Shared {
    fn send(&self, event: Event) {
        (self.sink)(event);
    }

    /// Reads a project again after its repository changed.
    fn relist(&self, repo: &RepoKey) {
        self.registry.forget(repo.path());
        self.list(&FoundRepo {
            common_dir: repo.path().to_path_buf(),
            root: self.roots.first().cloned().unwrap_or_default(),
        });
    }

    fn list(&self, found: &FoundRepo) {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let repo = self.registry.open(&found.common_dir)?;
            list_project(&repo, found, &self.roots, &self.config)
        }));
        let error = match result {
            Ok(Ok(listing)) => return self.send(Event::Listed(listing)),
            Ok(Err(error)) => format!("{error:#}"),
            Err(_) => "listing panicked".into(),
        };
        self.send(Event::ListFailed {
            repo: RepoKey::new(&found.common_dir),
            error,
        });
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    fetch_tx: Sender<Project>,
    forge_tx: Sender<Query>,
    /// Projects fetched and upstreams queried this session; each happens
    /// at most once.
    fetched: Mutex<HashSet<RepoKey>>,
    queried: Mutex<HashSet<String>>,
}

impl Engine {
    /// Starts discovery. Events go to `sink`, from several threads.
    pub fn start(
        config: Arc<Config>,
        registry: Arc<Registry>,
        supervisor: Arc<Supervisor>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Engine {
        let shared = Arc::new(Shared {
            sink: Box::new(sink),
            roots: normalize_roots(&config.roots),
            config: config.clone(),
            registry,
            supervisor,
        });

        let (list_tx, list_rx) = bounded::<FoundRepo>(1024);
        for _ in 0..config.workers.scan {
            let (shared, list_rx) = (shared.clone(), list_rx.clone());
            thread::spawn(move || {
                for found in list_rx {
                    shared.list(&found);
                }
            });
        }
        {
            let shared = shared.clone();
            thread::spawn(move || {
                let mut projects = 0;
                walk(
                    &shared.roots,
                    shared.config.max_depth,
                    &shared.config.skip_dirs,
                    || true,
                    |found| {
                        projects += 1;
                        let _ = list_tx.send(found);
                    },
                );
                drop(list_tx);
                shared.send(Event::DiscoveryDone { projects });
            });
        }

        let (fetch_tx, fetch_rx) = unbounded::<Project>();
        let (forge_tx, forge_rx) = unbounded::<Query>();
        for _ in 0..config.pick.jobs {
            let (fetch_shared, fetch_rx) = (shared.clone(), fetch_rx.clone());
            thread::spawn(move || {
                let shared = fetch_shared;
                for project in fetch_rx {
                    let error =
                        fetching::fetch(&shared.supervisor, &project.main_path, &project.repo)
                            .err()
                            .map(|error| format!("{error:#}"));
                    let fetched = error.is_none();
                    shared.send(Event::Fetched {
                        repo: project.repo.clone(),
                        error,
                    });
                    if fetched {
                        shared.relist(&project.repo);
                    }
                }
            });
            let (forge_shared, forge_rx) = (shared.clone(), forge_rx.clone());
            thread::spawn(move || {
                let shared = forge_shared;
                for query in forge_rx {
                    shared.send(match query {
                        Query::Requests {
                            identity,
                            forge,
                            at,
                        } => {
                            let at = at.as_ref().map(|(dir, repo)| (dir.as_path(), repo));
                            let result = forge::fetch(&shared.supervisor, &forge, at)
                                .map(|items| Requests {
                                    forge,
                                    fetched_at: now(),
                                    items,
                                })
                                .map_err(|error| format!("{error:#}"));
                            Event::Requests { identity, result }
                        }
                        Query::Details {
                            identity,
                            forge,
                            number,
                        } => Event::Details {
                            result: forge::details(&shared.supervisor, &forge, number)
                                .map_err(|error| format!("{error:#}")),
                            identity,
                            number,
                        },
                    });
                }
            });
        }

        Engine {
            shared,
            fetch_tx,
            forge_tx,
            fetched: Mutex::default(),
            queried: Mutex::default(),
        }
    }

    /// Reads a project again after something outside the engine changed
    /// its repository.
    pub fn relist(&self, repo: &RepoKey) {
        self.shared.relist(repo);
    }

    /// Clones a project in the background, next to `like` if given.
    pub fn start_clone(&self, identity: String, url: String, like: Option<PathBuf>) -> bool {
        let shared = self.shared.clone();
        thread::spawn(move || {
            let result = clone::destination(
                &url,
                like.as_deref(),
                &shared.roots,
                &shared.config.pick.clone_path,
            )
            .and_then(|dest| {
                clone::clone(&shared.supervisor, &url, &dest)?;
                Ok(dest)
            });
            let result = match result {
                Ok(dest) => {
                    let root = shared
                        .roots
                        .iter()
                        .find(|root| dest.starts_with(root))
                        .or(shared.roots.first())
                        .cloned()
                        .unwrap_or_default();
                    match std::fs::canonicalize(dest.join(".git")) {
                        Ok(common_dir) => {
                            shared.list(&FoundRepo { common_dir, root });
                            Ok(dest)
                        }
                        Err(error) => Err(format!("reading the clone: {error}")),
                    }
                }
                Err(error) => Err(format!("{error:#}")),
            };
            shared.send(Event::Cloned { identity, result });
        });
        true
    }

    /// Refreshes the open requests of an upstream this machine may not
    /// have a clone of, for a picker elsewhere. Returns whether a query
    /// was queued.
    pub fn query_upstream(&self, identity: String, forge: Forge) -> bool {
        let mut queried = self.queried.lock().unwrap_or_else(PoisonError::into_inner);
        if !queried.insert(identity.clone()) {
            return false;
        }
        let query = Query::Requests {
            identity,
            forge,
            at: None,
        };
        self.forge_tx.send(query).is_ok()
    }
}

/// What the picker asks of its engine.
pub trait Control {
    /// Fetches all remotes unless that happened recently. Returns whether a
    /// fetch was queued.
    fn fetch(&self, project: &Project) -> bool;
    /// Refreshes open requests. Returns whether a query was queued.
    fn query_requests(&self, project: &Project) -> bool;
    /// Loads what the forge knows about one request. Returns whether a
    /// query was queued.
    fn query_details(&self, identity: &str, forge: &Forge, number: u64) -> bool;
    /// Clones a project named by a link, next to `like` if given. Returns
    /// whether the clone started; a `cloned` event follows.
    fn clone_project(&self, identity: &str, url: &str, like: Option<&Path>) -> bool;
}

impl Control for Engine {
    fn fetch(&self, project: &Project) -> bool {
        let mut fetched = self.fetched.lock().unwrap_or_else(PoisonError::into_inner);
        if !fetched.insert(project.repo.clone()) {
            return false;
        }
        let minutes = self.shared.config.pick.fetch_minutes;
        let window = Duration::from_secs(minutes.saturating_mul(60));
        if fetched_within(project.repo.path(), window) {
            return false;
        }
        self.fetch_tx.send(project.clone()).is_ok()
    }

    fn query_requests(&self, project: &Project) -> bool {
        let Some(forge) = project_forge(&project.remotes) else {
            return false;
        };
        let mut queried = self.queried.lock().unwrap_or_else(PoisonError::into_inner);
        if !queried.insert(project.identity()) {
            return false;
        }
        // A project on another host has no directory or repository here.
        let at = project.host.is_none().then(|| {
            (
                project.main_path.as_path().to_path_buf(),
                project.repo.clone(),
            )
        });
        let query = Query::Requests {
            identity: project.identity(),
            forge,
            at,
        };
        self.forge_tx.send(query).is_ok()
    }

    fn query_details(&self, identity: &str, forge: &Forge, number: u64) -> bool {
        let query = Query::Details {
            identity: identity.to_owned(),
            forge: forge.clone(),
            number,
        };
        self.forge_tx.send(query).is_ok()
    }

    fn clone_project(&self, identity: &str, url: &str, like: Option<&Path>) -> bool {
        self.start_clone(
            identity.to_owned(),
            url.to_owned(),
            like.map(Path::to_path_buf),
        )
    }
}
