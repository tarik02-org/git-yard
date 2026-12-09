//! Picker rows and their order: which projects and targets show for a
//! query and scope, and how matches and recency combine.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32String};

use super::forge::{self, Request, Requests};
use super::listing::{Listing, Project, Target, history_key};
use super::query::Query;
use crate::core::ids::Timestamp;
use crate::git::remote::Forge;

pub struct Item {
    pub project: Arc<Project>,
    /// Shared with the same project on other hosts.
    pub identity: Arc<str>,
    pub target: Target,
    pub time: Option<Timestamp>,
    pub subject: Option<String>,
    pub base: bool,
    pub request: Option<(Forge, Request)>,
    /// Key into the pick history.
    pub key: String,
    haystack: Utf32String,
}

impl Item {
    /// Text of the branch column.
    pub fn branch_text(&self) -> String {
        match &self.target {
            Target::Worktree {
                branch: Some(branch),
                ..
            }
            | Target::Local { branch } => branch.clone(),
            Target::Worktree { path, branch: None } => format!(
                "(detached) {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            Target::Remote { remote, branch } => format!("{remote}/{branch}"),
            Target::Request { .. } => match &self.request {
                Some((_, request)) => match &request.fork_owner {
                    Some(owner) => format!("{owner}:{}", request.branch),
                    None => request.branch.clone(),
                },
                None => String::new(),
            },
        }
    }

    /// `#412 title · @author`, or the tip commit subject.
    pub fn info_text(&self) -> String {
        match &self.request {
            Some((forge, request)) => request_text(forge, request),
            None => self.subject.clone().unwrap_or_default(),
        }
    }
}

pub fn request_text(forge: &Forge, request: &Request) -> String {
    format!(
        "{}{} {} · @{}",
        forge.kind.sigil(),
        request.number,
        request.title,
        request.author
    )
}

/// Turns one project's listing and requests into rows. Requests attach to
/// the branch they are about; the rest become rows of their own.
pub fn items(listing: &Listing, requests: Option<&Requests>) -> Vec<Item> {
    let project = Arc::new(listing.project.clone());
    let identity: Arc<str> = project.identity().into();
    let pending: Vec<&Request> = requests.map_or_else(Vec::new, |r| r.items.iter().collect());
    let mut matched = vec![false; pending.len()];
    let mut items = Vec::with_capacity(listing.entries.len());
    for entry in &listing.entries {
        let request = requests.and_then(|requests| {
            pending
                .iter()
                .position(|request| forge::matches(request, entry, &project, &requests.forge))
        });
        if let Some(index) = request {
            matched[index] = true;
        }
        items.push(item(
            &project,
            &identity,
            entry.target.clone(),
            entry.time,
            entry.subject.clone(),
            entry.base,
            request.and_then(|index| Some((requests?.forge.clone(), pending[index].clone()))),
        ));
    }
    if let Some(requests) = requests {
        for (request, _) in pending
            .iter()
            .zip(&matched)
            .filter(|(_, matched)| !**matched)
        {
            items.push(item(
                &project,
                &identity,
                Target::Request {
                    number: request.number,
                },
                request.updated_at,
                None,
                false,
                Some((requests.forge.clone(), (*request).clone())),
            ));
        }
    }
    items
}

fn item(
    project: &Arc<Project>,
    identity: &Arc<str>,
    target: Target,
    time: Option<Timestamp>,
    subject: Option<String>,
    base: bool,
    request: Option<(Forge, Request)>,
) -> Item {
    let mut item = Item {
        key: history_key(project, &target),
        project: project.clone(),
        identity: identity.clone(),
        target,
        time,
        subject,
        base,
        request,
        haystack: Utf32String::default(),
    };
    let mut text = format!("{} {}", project.label, item.branch_text());
    if let Some((forge, request)) = &item.request {
        text.push_str(&format!(
            " {}{} {} {}",
            forge.kind.sigil(),
            request.number,
            request.title,
            request.author
        ));
    }
    item.haystack = Utf32String::from(text.as_str());
    item
}

/// One project, wherever it is cloned: the row to start from.
pub struct Group {
    pub identity: Arc<str>,
    pub label: String,
    /// The hosts that have it, this machine (`None`) first.
    pub hosts: Vec<Option<String>>,
    /// The host whose branches and requests show, and where new worktrees
    /// are made.
    pub active: Option<String>,
    pub worktrees: usize,
    pub requests: usize,
    /// Last use: the newest worktree or pick.
    pub time: Option<Timestamp>,
    /// Branch of the newest worktree.
    pub latest: Option<String>,
    pub key: String,
    haystack: Utf32String,
}

impl Group {
    /// Everything before the project name; projects are listed by it.
    pub fn namespace(&self) -> &str {
        self.label.rsplit_once('/').map_or("", |(head, _)| head)
    }
}

/// Merges rows into projects. `chosen` holds the hosts the user switched
/// projects to; the others prefer this machine.
pub fn groups(
    items: &[Item],
    requests: &HashMap<String, Requests>,
    picks: &BTreeMap<String, Timestamp>,
    chosen: &HashMap<String, Option<String>>,
) -> Vec<Group> {
    struct Seen<'a> {
        hosts: BTreeSet<&'a Option<String>>,
        worktrees: usize,
        time: Option<Timestamp>,
        latest: Option<(Option<Timestamp>, String)>,
    }
    let mut order: Vec<&Arc<str>> = Vec::new();
    let mut seen: HashMap<&str, Seen> = HashMap::new();
    for item in items {
        let entry = seen.entry(&item.identity).or_insert_with(|| {
            order.push(&item.identity);
            Seen {
                hosts: BTreeSet::new(),
                worktrees: 0,
                time: None,
                latest: None,
            }
        });
        entry.hosts.insert(&item.project.host);
        entry.time = entry.time.max(picks.get(&item.key).copied());
        if matches!(item.target, Target::Worktree { .. }) {
            entry.worktrees += 1;
            entry.time = entry.time.max(item.time);
            if entry
                .latest
                .as_ref()
                .is_none_or(|(time, _)| *time < item.time)
            {
                entry.latest = Some((item.time, item.branch_text()));
            }
        }
    }
    order
        .into_iter()
        .map(|identity| {
            let entry = &seen[&**identity];
            let hosts: Vec<Option<String>> =
                entry.hosts.iter().map(|host| (*host).clone()).collect();
            let active = chosen
                .get(&**identity)
                .filter(|host| hosts.contains(host))
                .unwrap_or(&hosts[0])
                .clone();
            let label = items
                .iter()
                .find(|item| item.identity == *identity && item.project.host == active)
                .map_or_else(String::new, |item| item.project.label.clone());
            Group {
                haystack: Utf32String::from(format!("{label} {identity}").as_str()),
                key: format!("project::{identity}"),
                identity: identity.clone(),
                label,
                hosts,
                active,
                worktrees: entry.worktrees,
                requests: requests
                    .get(&**identity)
                    .map_or(0, |requests| requests.items.len()),
                time: entry.time,
                latest: entry.latest.as_ref().map(|(_, branch)| branch.clone()),
            }
        })
        .collect()
}

fn kind_order(target: &Target) -> u8 {
    match target {
        Target::Worktree { .. } => 0,
        Target::Local { .. } => 1,
        Target::Request { .. } => 2,
        Target::Remote { .. } => 3,
    }
}

/// A row of the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Index into the groups.
    Group(usize),
    /// Index into the items.
    Item(usize),
}

pub struct Ranker {
    matcher: Matcher,
}

impl Default for Ranker {
    fn default() -> Self {
        Ranker {
            matcher: Matcher::new(nucleo_matcher::Config::DEFAULT),
        }
    }
}

impl Ranker {
    /// The rows to show, best first.
    ///
    /// Without a query and scope: the projects, namespace by namespace,
    /// most recently used first. Scoped to a project: all of its rows,
    /// worktrees first. With a query: every matching project and row;
    /// recency and kind add a bonus smaller than a few matched characters.
    ///
    /// Worktrees show from every host, since they exist there. Branches
    /// and requests show once, for the project's active host.
    pub fn rank(
        &mut self,
        groups: &[Group],
        items: &[Item],
        query: &str,
        scope: Option<&str>,
        picks: &BTreeMap<String, Timestamp>,
        now: Timestamp,
    ) -> Vec<Hit> {
        let recency = |item: &Item| picks.get(&item.key).copied().max(item.time);
        let active: HashMap<&str, &Option<String>> = groups
            .iter()
            .map(|group| (&*group.identity, &group.active))
            .collect();
        let shown = |item: &Item| {
            scope.is_none_or(|scope| &*item.identity == scope)
                && (matches!(item.target, Target::Worktree { .. })
                    || active.get(&*item.identity) == Some(&&item.project.host))
        };

        if query.trim().is_empty() {
            let Some(_) = scope else {
                let mut newest: HashMap<&str, Option<Timestamp>> = HashMap::new();
                for group in groups {
                    let newest = newest.entry(group.namespace()).or_default();
                    *newest = (*newest).max(group.time);
                }
                let mut order: Vec<usize> = (0..groups.len()).collect();
                order.sort_by(|&a, &b| {
                    let (a, b) = (&groups[a], &groups[b]);
                    newest[b.namespace()]
                        .cmp(&newest[a.namespace()])
                        .then(a.namespace().cmp(b.namespace()))
                        .then(b.time.cmp(&a.time))
                        .then(a.label.cmp(&b.label))
                });
                return order.into_iter().map(Hit::Group).collect();
            };
            let mut order: Vec<usize> = (0..items.len())
                .filter(|&index| shown(&items[index]))
                .collect();
            order.sort_by(|&a, &b| {
                let (a, b) = (&items[a], &items[b]);
                kind_order(&a.target)
                    .cmp(&kind_order(&b.target))
                    .then(recency(b).cmp(&recency(a)))
                    .then(a.project.host.cmp(&b.project.host))
            });
            return order.into_iter().map(Hit::Item).collect();
        }

        // Request numbers and links select rows outright; only the other
        // words are matched fuzzily, so `!581` never matches `issue-5817`.
        let query = Query::parse(query);
        let mut numbers = query.numbers.clone();
        numbers.extend(query.link.as_ref().and_then(|link| link.request));
        let linked = |identity: &str| {
            query
                .link
                .as_ref()
                .is_none_or(|link| identity.eq_ignore_ascii_case(&link.identity))
        };
        let numbered = |item: &Item| {
            numbers.is_empty()
                || item.request.as_ref().is_some_and(|(forge, request)| {
                    numbers
                        .iter()
                        .all(|named| named.kind == forge.kind && named.number == request.number)
                })
        };
        let pattern = Pattern::parse(&query.text, CaseMatching::Smart, Normalization::Smart);
        let mut score = |haystack: &Utf32String| match query.text.is_empty() {
            true => Some(0),
            false => pattern.score(haystack.slice(..), &mut self.matcher),
        };
        let mut scored: Vec<(u32, Option<Timestamp>, Hit)> = Vec::new();
        if scope.is_none() && numbers.is_empty() {
            for (index, group) in groups.iter().enumerate() {
                if !linked(&group.identity) {
                    continue;
                }
                if let Some(score) = score(&group.haystack) {
                    let bonus = recency_bonus(group.time.map(|time| now - time)) + GROUP_BONUS;
                    scored.push((score + bonus, group.time, Hit::Group(index)));
                }
            }
        }
        for (index, item) in items
            .iter()
            .enumerate()
            .filter(|(_, item)| shown(item) && linked(&item.identity) && numbered(item))
        {
            if let Some(score) = score(&item.haystack) {
                let age = recency(item).map(|time| now - time);
                let bonus = recency_bonus(age) + kind_bonus(&item.target);
                scored.push((score + bonus, recency(item), Hit::Item(index)));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        scored.into_iter().map(|(_, _, hit)| hit).collect()
    }
}

/// A project named by the search comes before its own rows.
const GROUP_BONUS: u32 = 12;

/// A matched character scores about 16, so these only reorder close matches.
fn recency_bonus(age: Option<Timestamp>) -> u32 {
    match age {
        Some(age) if age < 86_400 => 24,
        Some(age) if age < 7 * 86_400 => 16,
        Some(age) if age < 30 * 86_400 => 8,
        _ => 0,
    }
}

fn kind_bonus(target: &Target) -> u32 {
    match target {
        Target::Worktree { .. } => 8,
        Target::Local { .. } => 4,
        Target::Request { .. } => 2,
        Target::Remote { .. } => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ids::{RepoKey, YardPath};
    use crate::git::remote::Remote;
    use crate::pick::listing::Entry;

    const NOW: Timestamp = 1_000_000_000;

    fn listing(label: &str, entries: Vec<(Target, Timestamp, bool)>) -> Listing {
        Listing {
            project: Project {
                host: None,
                repo: RepoKey::new(format!("/{label}/.git")),
                label: label.into(),
                main_path: YardPath::new(format!("/{label}")),
                remotes: vec![Remote {
                    name: "origin".into(),
                    url: None,
                }],
            },
            entries: entries
                .into_iter()
                .map(|(target, age, base)| Entry {
                    target,
                    time: Some(NOW - age),
                    subject: None,
                    base,
                })
                .collect(),
        }
    }

    fn worktree(label: &str, branch: &str) -> Target {
        Target::Worktree {
            path: YardPath::new(format!("/{label}.{branch}")),
            branch: Some(branch.into()),
        }
    }

    fn fixture() -> Vec<Item> {
        let charts = listing(
            "charts",
            vec![
                (worktree("charts", "main"), 50, true),
                (worktree("charts", "feat"), 10, false),
                (
                    Target::Local {
                        branch: "develop".into(),
                    },
                    99,
                    true,
                ),
                (
                    Target::Local {
                        branch: "old".into(),
                    },
                    5,
                    false,
                ),
                (
                    Target::Remote {
                        remote: "origin".into(),
                        branch: "review-me".into(),
                    },
                    1,
                    false,
                ),
            ],
        );
        let api = listing("api", vec![(worktree("api", "main"), 20, true)]);
        let mut items = items(&charts, None);
        items.extend(super::items(&api, None));
        items
    }

    /// Ranks with nothing chosen: `[label]` for projects, `label branch`
    /// for rows, a host in front of what is not on this machine.
    fn rank(
        items: &[Item],
        query: &str,
        scope: Option<&str>,
        picks: &BTreeMap<String, Timestamp>,
        chosen: &HashMap<String, Option<String>>,
    ) -> Vec<String> {
        let groups = groups(items, &HashMap::new(), picks, chosen);
        Ranker::default()
            .rank(&groups, items, query, scope, picks, NOW)
            .into_iter()
            .map(|hit| match hit {
                Hit::Group(index) => format!("[{}]", groups[index].label),
                Hit::Item(index) => {
                    let item = &items[index];
                    let host = item.project.host.as_ref();
                    format!(
                        "{}{} {}",
                        host.map_or_else(String::new, |host| format!("{host}:")),
                        item.project.label,
                        item.branch_text()
                    )
                }
            })
            .collect()
    }

    #[test]
    fn empty_query_shows_projects_by_recency() {
        let items = fixture();
        let none = HashMap::new();
        assert_eq!(
            rank(&items, "", None, &BTreeMap::new(), &none),
            ["[charts]", "[api]"]
        );

        let mut picks = BTreeMap::new();
        let api_main = items
            .iter()
            .find(|item| item.project.label == "api")
            .unwrap();
        picks.insert(api_main.key.clone(), NOW);
        assert_eq!(rank(&items, "", None, &picks, &none), ["[api]", "[charts]"]);
    }

    #[test]
    fn scope_shows_every_row_of_the_project_worktrees_first() {
        let items = fixture();
        assert_eq!(
            rank(
                &items,
                "",
                Some("/charts/.git"),
                &BTreeMap::new(),
                &HashMap::new()
            ),
            [
                "charts feat",
                "charts main",
                "charts old",
                "charts develop",
                "charts origin/review-me"
            ]
        );
    }

    #[test]
    fn request_numbers_and_links_select_rows_exactly() {
        let mut charts = listing(
            "g/charts",
            vec![
                (worktree("charts", "main"), 50, true),
                (worktree("charts", "issue-5817"), 10, false),
            ],
        );
        charts.project.remotes[0].url = Some("git@gitlab.com:g/charts.git".into());
        let forge = crate::git::remote::project_forge(&charts.project.remotes).unwrap();
        let request = |number, branch: &str| Request {
            number,
            title: format!("change {number}"),
            author: "me".into(),
            branch: branch.into(),
            fork_owner: None,
            cross: false,
            updated_at: Some(NOW - 5),
        };
        let requests = Requests {
            forge,
            fetched_at: NOW,
            items: vec![request(581, "perf/x"), request(5810, "perf/y")],
        };
        let mut api = listing("g/api", vec![(worktree("api", "main"), 20, true)]);
        api.project.remotes[0].url = Some("git@gitlab.com:g/api.git".into());
        let mut items = items(&charts, Some(&requests));
        items.extend(super::items(&api, None));
        let none = HashMap::new();
        let picks = BTreeMap::new();

        assert_eq!(
            rank(&items, "!581", None, &picks, &none),
            ["g/charts perf/x"]
        );
        assert_eq!(
            rank(&items, "charts !581", None, &picks, &none),
            ["g/charts perf/x"]
        );
        assert_eq!(
            rank(&items, "api !581", None, &picks, &none),
            Vec::<String>::new()
        );
        assert_eq!(
            rank(
                &items,
                "https://gitlab.com/g/charts/-/merge_requests/5810",
                None,
                &picks,
                &none
            ),
            ["g/charts perf/y"]
        );
        assert_eq!(
            rank(&items, "git@gitlab.com:g/api.git", None, &picks, &none),
            ["[g/api]", "g/api main"]
        );
    }

    #[test]
    fn query_reaches_remote_branches_and_names_the_project_first() {
        let items = fixture();
        let none = HashMap::new();
        assert_eq!(
            rank(&items, "review", None, &BTreeMap::new(), &none),
            ["charts origin/review-me"]
        );
        assert_eq!(
            rank(&items, "api", None, &BTreeMap::new(), &none),
            ["[api]", "api main"]
        );
    }

    #[test]
    fn clones_on_several_hosts_are_one_project_with_one_set_of_branches() {
        let clone = |host: Option<&str>, worktree_age| {
            let mut listing = listing(
                "app",
                vec![
                    (worktree("app", "main"), worktree_age, true),
                    (
                        Target::Remote {
                            remote: "origin".into(),
                            branch: "fix".into(),
                        },
                        5,
                        false,
                    ),
                ],
            );
            listing.project.host = host.map(str::to_owned);
            listing.project.remotes[0].url = Some("git@github.com:org/app.git".into());
            listing
        };
        let mut items = items(&clone(None, 50), None);
        items.extend(super::items(&clone(Some("box"), 10), None));
        let identity = "github.com/org/app";
        let picks = BTreeMap::new();

        let mut chosen = HashMap::new();
        assert_eq!(rank(&items, "", None, &picks, &chosen), ["[app]"]);
        // Worktrees of every host; branches only where the project is active.
        assert_eq!(
            rank(&items, "", Some(identity), &picks, &chosen),
            ["box:app main", "app main", "app origin/fix"]
        );
        chosen.insert(identity.to_owned(), Some("box".to_owned()));
        assert_eq!(
            rank(&items, "", Some(identity), &picks, &chosen),
            ["box:app main", "app main", "box:app origin/fix"]
        );
    }
}
