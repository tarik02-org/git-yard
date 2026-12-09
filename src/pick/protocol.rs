//! What a picker and `git-yard serve` on another machine say to each
//! other: one JSON document per line, calls one way, messages the other.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::git::remote::Forge;

use super::engine::Event;
use super::forge::Request;
use super::launch::{Action, Switched};
use super::listing::{Project, Target};

/// Bumped when either side would misread the other.
pub const PROTOCOL: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
pub struct Call {
    pub id: u64,
    #[serde(flatten)]
    pub method: Method,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub enum Method {
    /// Fetches all remotes unless that happened recently. Answered by a
    /// `fetched` event either way.
    Fetch { project: Project },
    /// Switches to a target, creating its worktree if needed. Answered by
    /// a `result`; what the commands print arrives on stderr.
    Switch {
        project: Project,
        target: Target,
        request: Option<Box<(Forge, Request)>>,
        action: Action,
    },
    /// Lists an upstream's open requests with this host's forge CLIs.
    /// Answered by a `requests` event, unless already asked this session.
    Requests { identity: String, forge: Forge },
    /// Clones a project. Answered by a `cloned` event.
    Clone {
        identity: String,
        url: String,
        like: Option<PathBuf>,
    },
    /// Loads one request. Answered by a `details` event.
    Details {
        identity: String,
        forge: Forge,
        number: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    /// Always the first message.
    Hello {
        protocol: u32,
        version: String,
    },
    Event(Event),
    Result {
        id: u64,
        result: Result<Switched, String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ids::{RepoKey, YardPath};
    use crate::pick::listing::Listing;

    #[test]
    fn messages_and_calls_survive_a_line_of_json() {
        let project = Project {
            host: None,
            repo: RepoKey::new("/r/.git"),
            label: "r".into(),
            main_path: YardPath::new("/r"),
            remotes: vec![],
        };
        let listed = Message::Event(Event::Listed(Listing {
            project: project.clone(),
            entries: vec![],
        }));
        let line = serde_json::to_string(&listed).unwrap();
        assert!(
            line.starts_with(r#"{"type":"event","event":"listed","#),
            "{line}"
        );
        let Message::Event(Event::Listed(listing)) = serde_json::from_str(&line).unwrap() else {
            panic!("{line}");
        };
        assert_eq!(listing.project, project);

        let call = Call {
            id: 7,
            method: Method::Switch {
                project,
                target: Target::Local {
                    branch: "main".into(),
                },
                request: None,
                action: Action::Create {
                    name: "feat".into(),
                },
            },
        };
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.starts_with(r#"{"id":7,"method":"switch","#), "{line}");
        let call: Call = serde_json::from_str(&line).unwrap();
        assert!(matches!(
            call.method,
            Method::Switch { action: Action::Create { name }, .. } if name == "feat"
        ));

        let failed: Message =
            serde_json::from_str(r#"{"type":"result","id":7,"result":{"Err":"no"}}"#).unwrap();
        assert!(matches!(
            failed,
            Message::Result {
                id: 7,
                result: Err(_)
            }
        ));
    }
}
