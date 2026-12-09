//! Projects on other machines: one `git-yard serve` per configured host,
//! reached over SSH, whose events join the local engine's and which
//! carries out what the picker asks for there.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Sender, bounded};

use crate::core::config::Pick;
use crate::core::ids::RepoKey;
use crate::git::remote::{Forge, project_forge};

use super::engine::{Control, Engine, Event};
use super::forge::Request;
use super::launch::{Action, Switched};
use super::listing::{Project, Target};
use super::protocol::{Call, Message, Method, PROTOCOL};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostState {
    Connecting,
    Ready,
    Failed(String),
}

/// What reaches the picker from this machine (`host` is `None`) and the
/// others.
#[derive(Debug)]
pub enum Update {
    Event {
        host: Option<String>,
        event: Box<Event>,
    },
    Host {
        host: String,
        state: HostState,
    },
}

struct Connection {
    host: String,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    waiting: Mutex<HashMap<u64, Sender<Result<Switched, String>>>>,
    next: AtomicU64,
    /// Whether what the host prints goes to our stderr. Not while the
    /// picker owns the screen; then only the last line is kept.
    echo: AtomicBool,
    last_line: Mutex<Option<String>>,
    /// Projects fetched and upstreams queried this session; each happens
    /// at most once.
    fetched: Mutex<HashSet<RepoKey>>,
    queried: Mutex<HashSet<String>>,
}

impl Connection {
    fn call(&self, id: u64, method: Method) -> Result<()> {
        let mut line = serde_json::to_vec(&Call { id, method })?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().unwrap_or_else(PoisonError::into_inner);
        stdin.write_all(&line)?;
        stdin.flush()?;
        Ok(())
    }

    /// Passes on what the host says until it hangs up.
    fn read(&self, stdout: ChildStdout, stderr: JoinHandle<()>, updates: &Sender<Update>) {
        let state = |state| {
            let _ = updates.send(Update::Host {
                host: self.host.clone(),
                state,
            });
        };
        let mut lines = BufReader::new(stdout).lines();
        let mut failure = None;
        match lines
            .next()
            .and_then(Result::ok)
            .map(|line| serde_json::from_str::<Message>(&line))
        {
            Some(Ok(Message::Hello { protocol, .. })) if protocol == PROTOCOL => {
                state(HostState::Ready);
            }
            Some(Ok(Message::Hello { protocol, .. })) => {
                failure = Some(format!(
                    "speaks protocol {protocol}, not {PROTOCOL}; install the same git-yard there"
                ));
            }
            Some(_) => failure = Some("did not answer as git-yard serve".into()),
            None => {}
        }
        if failure.is_none() {
            for line in lines.map_while(Result::ok) {
                match serde_json::from_str::<Message>(&line) {
                    Ok(Message::Event(mut event)) => {
                        if let Event::Listed(listing) = &mut event {
                            listing.project.host = Some(self.host.clone());
                        }
                        let _ = updates.send(Update::Event {
                            host: Some(self.host.clone()),
                            event: Box::new(event),
                        });
                    }
                    Ok(Message::Result { id, result }) => {
                        let waiting = self
                            .waiting
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&id);
                        if let Some(waiting) = waiting {
                            let _ = waiting.send(result);
                        }
                    }
                    Ok(Message::Hello { .. }) => {}
                    Err(error) => {
                        failure =
                            Some(format!("sent a message this git-yard cannot read: {error}"));
                        break;
                    }
                }
            }
        }
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        // Whoever waits for a result learns that none will come.
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        // The last line of stderr says why SSH or the host gave up.
        let _ = stderr.join();
        let said = self
            .last_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        state(HostState::Failed(
            failure
                .or(said)
                .unwrap_or_else(|| "connection closed".into()),
        ));
    }
}

/// The connections to every configured host. Dropping it hangs up.
pub struct Hosts {
    connections: HashMap<String, Arc<Connection>>,
}

impl Hosts {
    /// Starts connecting to every host; how that goes arrives as updates.
    pub fn connect(config: &Pick, updates: &Sender<Update>) -> Hosts {
        let mut connections = HashMap::new();
        for host in &config.hosts {
            let state = |state| {
                let _ = updates.send(Update::Host {
                    host: host.clone(),
                    state,
                });
            };
            state(HostState::Connecting);
            let mut args = config.connect.iter().map(|arg| arg.replace("{host}", host));
            let mut command = Command::new(args.next().unwrap_or_default());
            command
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            // SAFETY: setsid is async-signal-safe and touches no parent
            // state. Without a terminal, SSH cannot prompt over the picker.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    state(HostState::Failed(format!(
                        "starting {}: {error}",
                        config.connect.first().map_or("", String::as_str)
                    )));
                    continue;
                }
            };
            let (Some(stdin), Some(stdout), Some(stderr)) =
                (child.stdin.take(), child.stdout.take(), child.stderr.take())
            else {
                unreachable!("all three streams are piped");
            };
            let connection = Arc::new(Connection {
                host: host.clone(),
                child: Mutex::new(child),
                stdin: Mutex::new(stdin),
                waiting: Mutex::default(),
                next: AtomicU64::new(0),
                echo: AtomicBool::new(false),
                last_line: Mutex::default(),
                fetched: Mutex::default(),
                queried: Mutex::default(),
            });
            let said = {
                let connection = connection.clone();
                thread::spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if connection.echo.load(Ordering::SeqCst) {
                            eprintln!("{line}");
                        } else if !line.trim().is_empty() {
                            *connection
                                .last_line
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner) = Some(line);
                        }
                    }
                })
            };
            {
                let (connection, updates) = (connection.clone(), updates.clone());
                thread::spawn(move || connection.read(stdout, said, &updates));
            }
            connections.insert(host.clone(), connection);
        }
        Hosts { connections }
    }

    /// Asks the project's host to fetch it. Returns whether it was asked.
    pub fn fetch(&self, project: &Project) -> bool {
        let Some(connection) = project
            .host
            .as_ref()
            .and_then(|host| self.connections.get(host))
        else {
            return false;
        };
        let fresh = connection
            .fetched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project.repo.clone());
        fresh
            && connection
                .call(
                    connection.next.fetch_add(1, Ordering::Relaxed),
                    Method::Fetch {
                        project: local(project),
                    },
                )
                .is_ok()
    }

    fn ready(&self, host: &str) -> Option<&Arc<Connection>> {
        let connection = self.connections.get(host)?;
        let alive = connection
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait()
            .is_ok_and(|status| status.is_none());
        alive.then_some(connection)
    }

    /// Asks a host for an upstream's open requests. Returns whether it was
    /// asked; not when it is gone or was asked already.
    pub fn query_requests(&self, host: &str, identity: &str, forge: &Forge) -> bool {
        let Some(connection) = self.ready(host) else {
            return false;
        };
        let fresh = connection
            .queried
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(identity.to_owned());
        fresh
            && connection
                .call(
                    connection.next.fetch_add(1, Ordering::Relaxed),
                    Method::Requests {
                        identity: identity.to_owned(),
                        forge: forge.clone(),
                    },
                )
                .is_ok()
    }

    /// Asks a host to clone a project. Returns whether it was asked.
    pub fn clone_project(
        &self,
        host: &str,
        identity: &str,
        url: &str,
        like: Option<&Path>,
    ) -> bool {
        let Some(connection) = self.ready(host) else {
            return false;
        };
        connection
            .call(
                connection.next.fetch_add(1, Ordering::Relaxed),
                Method::Clone {
                    identity: identity.to_owned(),
                    url: url.to_owned(),
                    like: like.map(Path::to_path_buf),
                },
            )
            .is_ok()
    }

    /// Asks a host about one request. Returns whether it was asked.
    pub fn query_details(&self, host: &str, identity: &str, forge: &Forge, number: u64) -> bool {
        let Some(connection) = self.ready(host) else {
            return false;
        };
        connection
            .call(
                connection.next.fetch_add(1, Ordering::Relaxed),
                Method::Details {
                    identity: identity.to_owned(),
                    forge: forge.clone(),
                    number,
                },
            )
            .is_ok()
    }

    /// Switches to a target on the project's host and waits for the
    /// result. What the host's commands print goes to our stderr.
    pub fn switch(
        &self,
        project: &Project,
        target: &Target,
        request: Option<&(Forge, Request)>,
        action: &Action,
    ) -> Result<Switched> {
        let host = project.host.as_deref().context("project is local")?;
        let connection = self
            .connections
            .get(host)
            .with_context(|| format!("{host} is not a configured host"))?;
        connection.echo.store(true, Ordering::SeqCst);
        let id = connection.next.fetch_add(1, Ordering::Relaxed);
        let (sender, result) = bounded(1);
        connection
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, sender);
        let method = Method::Switch {
            project: local(project),
            target: target.clone(),
            request: request.cloned().map(Box::new),
            action: action.clone(),
        };
        if connection.call(id, method).is_err() {
            bail!("{host} is not connected");
        }
        match result.recv() {
            Ok(result) => result.map_err(|error| anyhow!("{host}: {error}")),
            Err(_) => bail!("{host} hung up before answering"),
        }
    }
}

/// The project as its own host knows it.
fn local(project: &Project) -> Project {
    Project {
        host: None,
        ..project.clone()
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        for connection in self.connections.values() {
            let mut child = connection
                .child
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// This machine's engine and the other hosts as one thing to ask.
pub struct Sources {
    pub engine: Engine,
    pub hosts: Hosts,
    /// `pick.primary_host`.
    pub primary_host: Option<String>,
}

impl Sources {
    /// The host whose forge CLIs answer about a project: the configured
    /// one, else the project's own. `None` is this machine.
    fn primary_host<'a>(&'a self, project: Option<&'a Project>) -> Option<&'a str> {
        self.primary_host
            .as_deref()
            .or_else(|| project.and_then(|project| project.host.as_deref()))
    }
}

impl Control for Sources {
    fn fetch(&self, project: &Project) -> bool {
        match project.host {
            None => self.engine.fetch(project),
            Some(_) => self.hosts.fetch(project),
        }
    }

    /// Requests belong to the upstream, so any machine signed in to the
    /// forge can answer. One that cannot be asked leaves it to this one.
    fn query_requests(&self, project: &Project) -> bool {
        if let Some(host) = self.primary_host(Some(project))
            && let Some(forge) = project_forge(&project.remotes)
            && self.hosts.ready(host).is_some()
        {
            return self.hosts.query_requests(host, &project.identity(), &forge);
        }
        self.engine.query_requests(project)
    }

    fn query_details(&self, identity: &str, forge: &Forge, number: u64) -> bool {
        if let Some(host) = self.primary_host(None)
            && self.hosts.query_details(host, identity, forge, number)
        {
            return true;
        }
        self.engine.query_details(identity, forge, number)
    }

    /// Clones go to the primary host, or here without one.
    fn clone_project(&self, identity: &str, url: &str, like: Option<&Path>) -> bool {
        match &self.primary_host {
            Some(host) => self.hosts.clone_project(host, identity, url, like),
            None => self.engine.clone_project(identity, url, like),
        }
    }
}
