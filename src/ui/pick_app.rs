//! Picker state: projects first, then one fuzzy list of worktrees,
//! branches and requests, from this machine and the configured hosts.
//! Keys act on the rows as last drawn, so a list reshuffled by background
//! updates never opens a row the user did not see.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use tui_input::Input;
use tui_input::backend::crossterm::EventHandler;

use crate::core::config::Config;
use crate::core::ids::{Timestamp, now};
use crate::git::remote::{self, Forge, project_forge};
use crate::pick::clone;
use crate::pick::engine::{Control, Event};
use crate::pick::forge::{Details, Request, Requests};
use crate::pick::hosts::{HostState, Update};
use crate::pick::launch::{self, Action};
use crate::pick::listing::{Listing, Project, ProjectKey, Target};
use crate::pick::query::Query;
use crate::pick::rank::{self, Group, Hit, Item, Ranker};

use super::event_loop::{App, Flow};
use super::input::{DOUBLE_CLICK, Toast};
use super::view;

/// Typing pauses this long before the shown projects are fetched.
const REFRESH_DELAY: Duration = Duration::from_millis(350);
/// Projects among this many top results are fetched for a query.
const REFRESH_TOP: usize = 8;
/// The cursor rests on a row this long before the forge is asked about it.
const HOVER_DELAY: Duration = Duration::from_millis(150);

/// What the user chose, resolved after the terminal is restored.
#[derive(Debug)]
pub struct Choice {
    pub project: Arc<Project>,
    pub target: Target,
    pub request: Option<(Forge, Request)>,
    /// Pick history key.
    pub key: String,
    pub action: Action,
    /// Print the path regardless of the requested handoff (Alt-Enter).
    pub print_only: bool,
    /// The opener chosen from the menu; `None` leaves it to the command
    /// line.
    pub opener: Option<String>,
}

/// A project a link names that no host has: Enter clones it.
#[derive(Debug, PartialEq, Eq)]
pub struct CloneOffer {
    pub identity: String,
    pub url: String,
    /// Where it is cloned; `None` is this machine.
    pub host: Option<String>,
    /// Main worktree of a project with the same owner there.
    pub like: Option<PathBuf>,
}

/// The openers offered for the row under the cursor.
pub struct Menu {
    /// `None` is the handoff the command line asked for.
    pub openers: Vec<Option<String>>,
    pub cursor: usize,
}

pub struct PickApp<C: Control> {
    pub config: Arc<Config>,
    pub control: C,
    pub listings: HashMap<ProjectKey, Listing>,
    /// Open requests by project identity.
    pub requests: HashMap<String, Requests>,
    /// What the forge said about a request, by identity and number.
    pub details: HashMap<(String, u64), Result<Details, String>>,
    pub loading: HashSet<(String, u64)>,
    /// Projects confirmed by this run's discovery.
    pub fresh: HashSet<ProjectKey>,
    pub hosts: BTreeMap<String, HostState>,
    pub picks: BTreeMap<String, Timestamp>,
    pub items: Vec<Item>,
    pub groups: Vec<Group>,
    ranker: Ranker,
    pub results: Vec<Hit>,
    /// Index into `results`.
    pub cursor: usize,
    pub offset: usize,
    pub query: Input,
    /// Identity of the project the list is limited to.
    pub scope: Option<String>,
    /// Hosts the user switched projects to, by identity.
    chosen: HashMap<String, Option<String>>,
    /// Name being typed for a new branch.
    pub prompt: Option<Input>,
    pub menu: Option<Menu>,
    rerank: bool,
    refresh_at: Option<Instant>,
    /// The row the cursor rests on, and since when if the forge has not
    /// been asked about it yet.
    hover: Option<String>,
    hover_at: Option<Instant>,
    pub fetching: HashSet<ProjectKey>,
    pub querying: HashSet<String>,
    pub errors: Vec<String>,
    pub discovery_done: bool,
    /// Machines whose discovery finished; `None` is this one.
    discovered: HashSet<Option<String>>,
    /// The project being cloned.
    pub cloning: Option<String>,
    /// Open the only row as soon as it is the only one (`--select-1`).
    pub select_1: bool,
    /// Whether `select_1` started a clone already.
    cloned: bool,
    pub toast: Toast,
    pub now: Timestamp,
    pub list_area: Rect,
    /// Keys of the rows in the last frame, top to bottom, for the mouse.
    pub drawn: Vec<String>,
    /// The row the user put the cursor on. Reranks keep the cursor on it;
    /// if it disappears, Enter refuses instead of opening a neighbour.
    cursor_key: Option<String>,
    last_click: Option<(Instant, String)>,
}

impl<C: Control> PickApp<C> {
    pub fn new(
        config: Arc<Config>,
        control: C,
        listings: Vec<Listing>,
        requests: Vec<(String, Requests)>,
        picks: BTreeMap<String, Timestamp>,
        query: String,
    ) -> Self {
        let mut app = PickApp {
            control,
            // A host taken out of the config is forgotten.
            listings: listings
                .into_iter()
                .filter(|listing| {
                    listing
                        .project
                        .host
                        .as_ref()
                        .is_none_or(|host| config.pick.hosts.contains(host))
                })
                .map(|listing| (listing.project.key(), listing))
                .collect(),
            requests: requests.into_iter().collect(),
            details: HashMap::new(),
            loading: HashSet::new(),
            fresh: HashSet::new(),
            hosts: BTreeMap::new(),
            picks,
            items: Vec::new(),
            groups: Vec::new(),
            ranker: Ranker::default(),
            results: Vec::new(),
            cursor: 0,
            offset: 0,
            refresh_at: (!query.is_empty()).then(Instant::now),
            query: Input::new(query),
            scope: None,
            chosen: HashMap::new(),
            prompt: None,
            menu: None,
            rerank: true,
            hover: None,
            hover_at: None,
            fetching: HashSet::new(),
            querying: HashSet::new(),
            errors: Vec::new(),
            discovery_done: false,
            discovered: HashSet::new(),
            cloning: None,
            select_1: false,
            cloned: false,
            toast: Toast::default(),
            now: now(),
            list_area: Rect::default(),
            drawn: Vec::new(),
            cursor_key: None,
            last_click: None,
            config,
        };
        let projects: Vec<ProjectKey> = app.listings.keys().cloned().collect();
        for project in projects {
            app.rebuild(&project);
        }
        app
    }

    pub fn apply(&mut self, update: Update) {
        let (host, event) = match update {
            Update::Host { host, state } => {
                if let HostState::Failed(error) = &state {
                    self.errors.push(format!("{host}: {error}"));
                }
                self.hosts.insert(host, state);
                return;
            }
            Update::Event { host, event } => (host, event),
        };
        match *event {
            Event::Listed(listing) => {
                let project = listing.project.key();
                self.fresh.insert(project.clone());
                self.listings.insert(project.clone(), listing);
                self.rebuild(&project);
            }
            Event::ListFailed { repo, error } => {
                self.errors
                    .push(format!("{}: {error}", ProjectKey { host, repo }));
            }
            Event::DiscoveryDone { .. } => {
                if host.is_none() {
                    self.discovery_done = true;
                }
                self.discovered.insert(host.clone());
                let vanished: Vec<ProjectKey> = self
                    .listings
                    .keys()
                    .filter(|project| project.host == host && !self.fresh.contains(*project))
                    .cloned()
                    .collect();
                for project in vanished {
                    self.listings.remove(&project);
                    self.rebuild(&project);
                }
            }
            Event::Fetched { repo, error } => {
                let project = ProjectKey { host, repo };
                self.fetching.remove(&project);
                if let Some(error) = error {
                    let label = self.listings.get(&project).map_or_else(
                        || project.to_string(),
                        |listing| listing.project.label.clone(),
                    );
                    self.errors.push(format!("fetch {label}: {error}"));
                }
            }
            Event::Requests { identity, result } => {
                self.querying.remove(&identity);
                match result {
                    Ok(requests) => {
                        self.requests.insert(identity.clone(), requests);
                        let projects: Vec<ProjectKey> = self
                            .items
                            .iter()
                            .filter(|item| *item.identity == identity)
                            .map(|item| item.project.key())
                            .collect::<HashSet<_>>()
                            .into_iter()
                            .collect();
                        for project in projects {
                            self.rebuild(&project);
                        }
                    }
                    Err(error) => self.errors.push(format!("requests {identity}: {error}")),
                }
            }
            Event::Details {
                identity,
                number,
                result,
            } => {
                let key = (identity, number);
                self.loading.remove(&key);
                self.details.insert(key, result);
            }
            Event::Cloned { identity, result } => {
                if self.cloning.as_ref() == Some(&identity) {
                    self.cloning = None;
                }
                match result {
                    Ok(path) => {
                        self.toast.say(format!("cloned into {}", path.display()));
                        // Load the requests a link may name.
                        self.refresh_at = Some(Instant::now());
                    }
                    Err(error) => {
                        self.toast.say(format!("clone failed: {error}"));
                        self.errors.push(format!("clone {identity}: {error}"));
                    }
                }
            }
        }
    }

    /// Replaces one project's rows.
    fn rebuild(&mut self, project: &ProjectKey) {
        self.results.clear();
        self.items
            .retain(|item| item.project.host != project.host || item.project.repo != project.repo);
        if let Some(listing) = self.listings.get(project) {
            let requests = self.requests.get(&listing.project.identity());
            self.items.extend(rank::items(listing, requests));
        }
        self.rerank = true;
    }

    /// Re-ranks after changes, keeping the cursor on the same row.
    pub fn refresh(&mut self) {
        if !std::mem::take(&mut self.rerank) {
            return;
        }
        self.groups = rank::groups(&self.items, &self.requests, &self.picks, &self.chosen);
        self.results = self.ranker.rank(
            &self.groups,
            &self.items,
            self.query.value(),
            self.scope.as_deref(),
            &self.picks,
            self.now,
        );
        let kept = self.cursor_key.as_ref().and_then(|key| self.position(key));
        self.cursor = kept
            .unwrap_or(self.cursor)
            .min(self.results.len().saturating_sub(1));
        if self.cursor_key.is_none() {
            self.cursor_key = self.selected_key();
        }
    }

    pub fn key_of(&self, hit: Hit) -> &str {
        match hit {
            Hit::Group(index) => &self.groups[index].key,
            Hit::Item(index) => &self.items[index].key,
        }
    }

    pub fn selected(&self) -> Option<Hit> {
        self.results.get(self.cursor).copied()
    }

    fn selected_key(&self) -> Option<String> {
        self.selected().map(|hit| self.key_of(hit).to_owned())
    }

    pub fn selected_item(&self) -> Option<&Item> {
        match self.selected()? {
            Hit::Item(index) => Some(&self.items[index]),
            Hit::Group(_) => None,
        }
    }

    pub fn group(&self, identity: &str) -> Option<&Group> {
        self.groups
            .iter()
            .find(|group| &*group.identity == identity)
    }

    /// The project on each host that has it, the active host's first.
    fn projects_of(&self, identity: &str) -> Vec<Arc<Project>> {
        let active = self.group(identity).map(|group| &group.active);
        let mut seen = HashSet::new();
        let mut projects: Vec<Arc<Project>> = self
            .items
            .iter()
            .filter(|item| &*item.identity == identity)
            .filter(|item| seen.insert(&item.project.host))
            .map(|item| item.project.clone())
            .collect();
        projects.sort_by_key(|project| Some(&project.host) != active);
        projects
    }

    fn identity_of(&self, hit: Hit) -> &str {
        match hit {
            Hit::Group(index) => &self.groups[index].identity,
            Hit::Item(index) => &self.items[index].identity,
        }
    }

    /// Fetches the projects the user is looking at and refreshes their
    /// requests.
    fn refresh_shown(&mut self) {
        let query = Query::parse(self.query.value());
        // Asking every project about a number refreshes requests only;
        // fetching them all would cost far more than it shows.
        let everywhere = self.scope.is_none()
            && query.link.is_none()
            && !query.numbers.is_empty()
            && query.text.is_empty();
        let identities: Vec<String> = match &self.scope {
            Some(scope) => vec![scope.clone()],
            None if self.query.value().trim().is_empty() => Vec::new(),
            None if query.link.is_some() => {
                let link = query
                    .link
                    .as_ref()
                    .map_or("", |link| link.identity.as_str());
                self.groups
                    .iter()
                    .filter(|group| group.identity.eq_ignore_ascii_case(link))
                    .map(|group| group.identity.to_string())
                    .collect()
            }
            // A request number alone may be in any project of its forge:
            // ask about all of them.
            None if everywhere => self
                .groups
                .iter()
                .filter(|group| {
                    self.projects_of(&group.identity)
                        .first()
                        .is_some_and(|project| {
                            project_forge(&project.remotes).is_some_and(|forge| {
                                query.numbers.iter().all(|named| named.kind == forge.kind)
                            })
                        })
                })
                .map(|group| group.identity.to_string())
                .collect(),
            None => {
                let mut seen = HashSet::new();
                let shown: Vec<String> = self
                    .results
                    .iter()
                    .map(|&hit| self.identity_of(hit))
                    .filter(|identity| seen.insert(*identity))
                    .take(REFRESH_TOP)
                    .map(str::to_owned)
                    .collect();
                if shown.is_empty() {
                    // A request number matches nothing until requests are
                    // loaded: refresh projects named by any search word.
                    self.identities_named_in_query()
                } else {
                    shown
                }
            }
        };
        for identity in identities {
            let projects = self.projects_of(&identity);
            for project in projects.iter().filter(|_| !everywhere) {
                if self.control.fetch(project) {
                    self.fetching.insert(project.key());
                }
            }
            if let Some(project) = projects.first() {
                self.refresh_requests(&identity, project);
            }
        }
    }

    fn refresh_requests(&mut self, identity: &str, project: &Project) {
        let stale_after = self.config.pick.request_minutes as i64 * 60;
        let fresh = self
            .requests
            .get(identity)
            .is_some_and(|requests| self.now - requests.fetched_at < stale_after);
        if !fresh && self.control.query_requests(project) {
            self.querying.insert(identity.to_owned());
        }
    }

    fn identities_named_in_query(&self) -> Vec<String> {
        let words: Vec<String> = Query::parse(self.query.value())
            .text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        self.groups
            .iter()
            .filter(|group| {
                let label = group.label.to_lowercase();
                words.iter().any(|word| label.contains(word.as_str()))
            })
            .take(REFRESH_TOP)
            .map(|group| group.identity.to_string())
            .collect()
    }

    /// The clone a link in the search offers: a project no machine has,
    /// once the one it would be cloned on has listed all of its own.
    pub fn clone_offer(&self) -> Option<CloneOffer> {
        if self.scope.is_some() || self.cloning.is_some() {
            return None;
        }
        let link = Query::parse(self.query.value()).link?;
        if self
            .groups
            .iter()
            .any(|group| group.identity.eq_ignore_ascii_case(&link.identity))
        {
            return None;
        }
        let host = self.config.pick.primary_host.clone();
        if let Some(name) = &host
            && self.hosts.get(name) != Some(&HostState::Ready)
        {
            return None;
        }
        if !self.discovered.contains(&host) {
            return None;
        }
        let forge = remote::forge("origin", &link.clone_url)?;
        let like = self
            .listings
            .values()
            .filter(|listing| listing.project.host == host)
            .filter(|listing| {
                project_forge(&listing.project.remotes)
                    .is_some_and(|other| clone::is_sibling(&forge, &other))
            })
            .map(|listing| listing.project.main_path.as_path().to_path_buf())
            .min();
        Some(CloneOffer {
            identity: link.identity,
            url: link.clone_url,
            host,
            like,
        })
    }

    fn start_clone(&mut self) -> bool {
        let Some(offer) = self.clone_offer() else {
            return false;
        };
        if self
            .control
            .clone_project(&offer.identity, &offer.url, offer.like.as_deref())
        {
            self.toast.say(format!(
                "cloning {} on {}…",
                offer.identity,
                offer.host.as_deref().unwrap_or("this machine")
            ));
            self.cloning = Some(offer.identity);
        } else {
            self.toast.say("could not start the clone");
        }
        true
    }

    /// Notes which row the cursor rests on; the forge is asked about it
    /// once it has stayed there.
    fn track_hover(&mut self) {
        let key = self.selected_key();
        if key != self.hover {
            self.hover = key;
            self.hover_at = self.hover.is_some().then(Instant::now);
        }
    }

    /// Loads what the details pane shows for the row under the cursor: a
    /// project's open requests, or a request's details.
    fn load_hovered(&mut self) {
        match self.selected() {
            Some(Hit::Group(index)) => {
                let identity = self.groups[index].identity.to_string();
                if let Some(project) = self.projects_of(&identity).first() {
                    self.refresh_requests(&identity, project);
                }
            }
            Some(Hit::Item(index)) => {
                let item = &self.items[index];
                let Some((forge, request)) = &item.request else {
                    return;
                };
                let key = (item.identity.to_string(), request.number);
                if !self.details.contains_key(&key)
                    && !self.loading.contains(&key)
                    && self.control.query_details(&key.0, forge, request.number)
                {
                    self.loading.insert(key);
                }
            }
            None => {}
        }
    }

    fn query_changed(&mut self) {
        self.cursor_key = None;
        self.cursor = 0;
        self.offset = 0;
        self.rerank = true;
        self.refresh_at = Some(Instant::now());
    }

    fn set_scope(&mut self, scope: Option<String>) {
        self.scope = scope;
        self.query.reset();
        self.query_changed();
    }

    fn move_cursor(&mut self, delta: isize) {
        let last = self.results.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(delta).min(last);
        self.cursor_key = self.selected_key();
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.results.iter().position(|&hit| self.key_of(hit) == key)
    }

    /// The row the user put the cursor on, unless it is gone.
    fn hit(&mut self, key: Option<String>) -> Option<Hit> {
        let key = key?;
        let hit = self.position(&key).map(|position| self.results[position]);
        if hit.is_none() {
            self.toast.say("that row is gone; pick again");
            self.cursor_key = self.selected_key();
        }
        hit
    }

    /// Chooses a row: a project opens its rows, anything else leaves the
    /// picker to be opened.
    fn choose(
        &mut self,
        key: Option<String>,
        action: Action,
        print_only: bool,
        opener: Option<String>,
    ) -> Option<Choice> {
        let item = match self.hit(key)? {
            Hit::Group(index) => {
                let identity = self.groups[index].identity.to_string();
                self.set_scope(Some(identity));
                return None;
            }
            Hit::Item(index) => &self.items[index],
        };
        if let Some(host) = &item.project.host
            && self.hosts.get(host) != Some(&HostState::Ready)
        {
            self.toast.say(format!("{host} is not connected"));
            return None;
        }
        let choice = Choice {
            project: item.project.clone(),
            target: item.target.clone(),
            request: item.request.clone(),
            key: item.key.clone(),
            action,
            print_only,
            opener,
        };
        // Catch impossible combinations before leaving the screen.
        match launch::validate(&choice.target, choice.request.as_ref(), &choice.action) {
            Ok(()) => Some(choice),
            Err(error) => {
                self.toast.say(format!("{error:#}"));
                None
            }
        }
    }

    /// Offers the openers that have a command for where the row is.
    fn open_menu(&mut self) {
        let Some(item) = self.selected_item() else {
            self.toast.say("open the project, then pick what to open");
            return;
        };
        let remote = item.project.host.is_some();
        let mut openers = vec![None];
        openers.extend(
            self.config
                .pick
                .openers
                .iter()
                .filter(|(_, opener)| {
                    !(if remote {
                        &opener.remote
                    } else {
                        &opener.local
                    })
                    .is_empty()
                })
                .map(|(name, _)| Some(name.clone())),
        );
        if openers.len() == 1 {
            self.toast.say("no openers configured for this row");
        } else {
            self.menu = Some(Menu { openers, cursor: 0 });
        }
    }

    /// Moves the scoped or selected project to its next host: its branches
    /// and requests show for that host, and new worktrees are made there.
    fn next_host(&mut self) {
        let identity = match (&self.scope, self.selected()) {
            (Some(scope), _) => scope.clone(),
            (None, Some(hit)) => self.identity_of(hit).to_owned(),
            (None, None) => return,
        };
        let Some(group) = self.group(&identity) else {
            return;
        };
        if group.hosts.len() < 2 {
            self.toast.say("this project is on one host only");
            return;
        }
        let current = group.hosts.iter().position(|host| *host == group.active);
        let next = group.hosts[(current.unwrap_or(0) + 1) % group.hosts.len()].clone();
        self.toast.say(format!(
            "branches and new worktrees on {}",
            next.as_deref().unwrap_or("this machine")
        ));
        self.chosen.insert(identity, next);
        self.rerank = true;
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Flow<Option<Choice>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl && key.code == KeyCode::Char('c') {
            return Flow::Exit(None);
        }

        if let Some(mut name) = self.prompt.take() {
            match key.code {
                KeyCode::Esc => return Flow::Continue,
                KeyCode::Enter => {
                    let branch = name.value().trim().to_owned();
                    if branch.is_empty() {
                        self.toast.say("enter a branch name");
                    } else if let Some(choice) = self.choose(
                        self.cursor_key.clone(),
                        Action::Create { name: branch },
                        false,
                        None,
                    ) {
                        return Flow::Exit(Some(choice));
                    }
                }
                KeyCode::Char(c) if c.is_whitespace() => {}
                _ => {
                    name.handle_event(&TermEvent::Key(key));
                }
            }
            self.prompt = Some(name);
            return Flow::Continue;
        }

        if let Some(mut menu) = self.menu.take() {
            let last = menu.openers.len() - 1;
            let picked = match key.code {
                KeyCode::Esc => return Flow::Continue,
                KeyCode::Enter => Some(menu.cursor),
                KeyCode::Char(digit @ '1'..='9') => {
                    Some(digit as usize - '1' as usize).filter(|index| *index <= last)
                }
                KeyCode::Left | KeyCode::Up | KeyCode::BackTab => {
                    menu.cursor = menu.cursor.checked_sub(1).unwrap_or(last);
                    None
                }
                KeyCode::Right | KeyCode::Down | KeyCode::Tab => {
                    menu.cursor = if menu.cursor == last {
                        0
                    } else {
                        menu.cursor + 1
                    };
                    None
                }
                _ => None,
            };
            let Some(picked) = picked else {
                self.menu = Some(menu);
                return Flow::Continue;
            };
            let opener = menu.openers.swap_remove(picked);
            return match self.choose(self.cursor_key.clone(), Action::Open, false, opener) {
                Some(choice) => Flow::Exit(Some(choice)),
                None => Flow::Continue,
            };
        }

        let page = usize::from(self.list_area.height.max(1)) as isize;
        match key.code {
            KeyCode::Enter => {
                if self.results.is_empty() && self.start_clone() {
                    return Flow::Continue;
                }
                if let Some(choice) = self.choose(self.cursor_key.clone(), Action::Open, alt, None)
                {
                    return Flow::Exit(Some(choice));
                }
            }
            KeyCode::Esc => {
                if !self.query.value().is_empty() {
                    self.query.reset();
                    self.query_changed();
                } else if self.scope.is_some() {
                    self.set_scope(None);
                } else {
                    return Flow::Exit(None);
                }
            }
            KeyCode::Up => self.move_cursor(-1),
            KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('p' | 'k') if ctrl => self.move_cursor(-1),
            KeyCode::Char('n' | 'j') if ctrl => self.move_cursor(1),
            KeyCode::PageUp => self.move_cursor(-page),
            KeyCode::PageDown => self.move_cursor(page),
            KeyCode::Tab => {
                if self.scope.is_some() {
                    self.set_scope(None);
                } else if let Some(hit) = self.selected() {
                    let scope = self.identity_of(hit).to_owned();
                    self.set_scope(Some(scope));
                }
            }
            KeyCode::BackTab => self.set_scope(None),
            KeyCode::Char('o') if ctrl => match self.selected_item() {
                Some(item) if matches!(item.target, Target::Request { .. }) => {
                    self.toast
                        .say("open the request first, then branch off its worktree");
                }
                Some(_) => self.prompt = Some(Input::default()),
                None => self
                    .toast
                    .say("open the project, then pick the branch to start from"),
            },
            KeyCode::Char('x') if ctrl => self.open_menu(),
            KeyCode::Char('t') if ctrl => self.next_host(),
            KeyCode::Backspace if self.query.value().is_empty() && self.scope.is_some() => {
                self.set_scope(None);
            }
            _ => {
                if self
                    .query
                    .handle_event(&TermEvent::Key(key))
                    .is_some_and(|change| change.value)
                {
                    self.query_changed();
                }
            }
        }
        Flow::Continue
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Flow<Option<Choice>> {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.move_cursor(3),
            MouseEventKind::ScrollUp => self.move_cursor(-3),
            MouseEventKind::Down(MouseButton::Left) => {
                let area = self.list_area;
                if mouse.row < area.y || mouse.row >= area.y + area.height {
                    return Flow::Continue;
                }
                let Some(key) = self.drawn.get(usize::from(mouse.row - area.y)).cloned() else {
                    return Flow::Continue;
                };
                if let Some(position) = self.position(&key) {
                    self.cursor = position;
                    self.cursor_key = Some(key.clone());
                }
                let double = self
                    .last_click
                    .as_ref()
                    .is_some_and(|(at, last)| *last == key && at.elapsed() < DOUBLE_CLICK);
                self.last_click = Some((Instant::now(), key.clone()));
                if double && let Some(choice) = self.choose(Some(key), Action::Open, false, None) {
                    return Flow::Exit(Some(choice));
                }
            }
            _ => {}
        }
        Flow::Continue
    }
}

impl<C: Control> App for PickApp<C> {
    type Event = Update;
    type Output = Option<Choice>;

    fn on_input(&mut self, event: TermEvent) -> Flow<Option<Choice>> {
        match event {
            TermEvent::Key(key) => self.on_key(key),
            TermEvent::Mouse(mouse) => self.on_mouse(mouse),
            _ => Flow::Continue,
        }
    }

    fn on_event(&mut self, event: Update) {
        self.apply(event);
    }

    fn on_tick(&mut self) {
        self.now = now();
    }

    fn on_signal(&mut self, _repeated: bool) -> Flow<Option<Choice>> {
        Flow::Exit(None)
    }

    fn settle(&mut self) {
        self.refresh();
        self.track_hover();
    }

    fn finished(&mut self) -> Option<Option<Choice>> {
        if !self.select_1 {
            return None;
        }
        self.refresh();
        match self.results.as_slice() {
            [Hit::Item(index)] => {
                let key = self.items[*index].key.clone();
                self.cursor_key = Some(key.clone());
                self.choose(Some(key), Action::Open, false, None).map(Some)
            }
            [] if !self.cloned && self.clone_offer().is_some() => {
                self.cloned = self.start_clone();
                None
            }
            _ => None,
        }
    }

    fn wake_at(&self) -> Option<Instant> {
        let refresh = self.refresh_at.map(|at| at + REFRESH_DELAY);
        let hover = self.hover_at.map(|at| at + HOVER_DELAY);
        refresh.into_iter().chain(hover).min()
    }

    fn on_wake(&mut self) {
        let now = Instant::now();
        if self.refresh_at.is_some_and(|at| at + REFRESH_DELAY <= now) {
            self.refresh_at = None;
            self.refresh_shown();
        }
        if self.hover_at.is_some_and(|at| at + HOVER_DELAY <= now) {
            self.hover_at = None;
            self.load_hovered();
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        view::pick::draw(self, frame);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ratatui::crossterm::event::{KeyEventKind, KeyEventState};

    use super::*;
    use crate::core::ids::{RepoKey, YardPath};
    use crate::pick::listing::Entry;

    struct Quiet;

    impl Control for Quiet {
        fn fetch(&self, _: &Project) -> bool {
            false
        }
        fn query_requests(&self, _: &Project) -> bool {
            false
        }
        fn query_details(&self, _: &str, _: &Forge, _: u64) -> bool {
            false
        }
        fn clone_project(&self, _: &str, _: &str, _: Option<&Path>) -> bool {
            true
        }
    }

    fn key(label: &str) -> ProjectKey {
        ProjectKey {
            host: None,
            repo: RepoKey::new(format!("/{label}/.git")),
        }
    }

    fn listing(label: &str, branches: &[(&str, i64)]) -> Listing {
        Listing {
            project: Project {
                host: None,
                repo: key(label).repo,
                label: label.into(),
                main_path: YardPath::new(format!("/{label}")),
                remotes: vec![],
            },
            entries: branches
                .iter()
                .map(|(branch, time)| Entry {
                    target: Target::Worktree {
                        path: YardPath::new(format!("/{label}.{branch}")),
                        branch: Some((*branch).into()),
                    },
                    time: Some(*time),
                    subject: None,
                    base: false,
                })
                .collect(),
        }
    }

    fn listed(listing: Listing) -> Update {
        Update::Event {
            host: None,
            event: Box::new(Event::Listed(listing)),
        }
    }

    fn app(listings: Vec<Listing>, query: &str) -> PickApp<Quiet> {
        let mut app = PickApp::new(
            Arc::new(Config::default()),
            Quiet,
            listings,
            vec![],
            BTreeMap::new(),
            query.into(),
        );
        app.refresh();
        app
    }

    fn enter() -> KeyEvent {
        KeyEvent {
            code: KeyCode::Enter,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn enter_opens_the_row_the_cursor_was_put_on_even_if_the_list_moved() {
        let mut app = app(vec![listing("a", &[("feat-old", 10)])], "feat");
        assert_eq!(app.selected_item().unwrap().project.label, "a");

        // A newer worktree arrives before the key is handled and ranks on
        // top, where the cursor index pointed.
        app.apply(listed(listing("b", &[("feat-new", 99)])));
        app.refresh();
        let Flow::Exit(Some(choice)) = app.on_key(enter()) else {
            panic!("enter did not choose");
        };
        assert_eq!(choice.project.label, "a");

        // Typing ahead acts on the moved cursor without waiting for a frame.
        app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        let Flow::Exit(Some(choice)) = app.on_key(enter()) else {
            panic!("enter did not choose");
        };
        assert_eq!(choice.project.label, "b");

        // A row that vanished is not replaced by its neighbour.
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.listings.remove(&key("a"));
        app.rebuild(&key("a"));
        app.refresh();
        assert!(matches!(app.on_key(enter()), Flow::Continue));
        let Flow::Exit(Some(choice)) = app.on_key(enter()) else {
            panic!("second enter did not choose");
        };
        assert_eq!(choice.project.label, "b");
    }

    #[test]
    fn enter_on_a_project_shows_its_rows_and_a_lost_host_opens_nothing() {
        let mut remote = listing("a", &[("main", 10)]);
        remote.project.host = Some("box".into());
        let mut config = Config::default();
        config.pick.hosts = vec!["box".into()];
        let mut app = PickApp::new(
            Arc::new(config),
            Quiet,
            vec![remote],
            vec![],
            BTreeMap::new(),
            String::new(),
        );
        app.refresh();
        assert!(matches!(app.selected(), Some(Hit::Group(_))));

        assert!(matches!(app.on_key(enter()), Flow::Continue));
        app.refresh();
        assert_eq!(app.selected_item().unwrap().branch_text(), "main");

        // Rows of a host come from the cache until it answers.
        assert!(matches!(app.on_key(enter()), Flow::Continue));
        app.apply(Update::Host {
            host: "box".into(),
            state: HostState::Ready,
        });
        let Flow::Exit(Some(choice)) = app.on_key(enter()) else {
            panic!("enter did not choose");
        };
        assert_eq!(choice.project.host.as_deref(), Some("box"));
    }

    #[test]
    fn select_1_opens_the_only_row_once_it_is_the_only_one() {
        let mut app = app(vec![listing("a", &[("feat-x", 10)])], "feat");
        app.select_1 = true;
        app.apply(listed(listing("b", &[("feat-y", 20)])));
        assert!(app.finished().is_none(), "two rows match");
        app.query = Input::new("feat-x".into());
        app.query_changed();
        let Some(Some(choice)) = app.finished() else {
            panic!("the only row was not opened");
        };
        assert_eq!(choice.project.label, "a");
    }
}
