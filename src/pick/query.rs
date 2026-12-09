//! What a search names besides text to match: request numbers (`!581`,
//! `#12`) and links to a project or one of its requests, as copied from a
//! browser or a clone command.

use crate::git::remote::{self, ForgeKind, Remote};

/// A request named by number, with the forge its sigil implies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number {
    pub kind: ForgeKind,
    pub number: u64,
}

/// A link to a project, and maybe one of its requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The project's identity, as clones of it share.
    pub identity: String,
    /// What to clone it from: the clone URL as given, or SSH for a page,
    /// as forge CLIs set up Git to use.
    pub clone_url: String,
    pub request: Option<Number>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// The words left to match fuzzily.
    pub text: String,
    pub numbers: Vec<Number>,
    pub link: Option<Link>,
}

impl Query {
    pub fn parse(query: &str) -> Query {
        let mut parsed = Query::default();
        let mut words = Vec::new();
        for word in query.split_whitespace() {
            if parsed.link.is_none()
                && let Some(link) = link(word)
            {
                parsed.link = Some(link);
            } else if let Some(number) = number(word) {
                parsed.numbers.push(number);
            } else {
                words.push(word);
            }
        }
        parsed.text = words.join(" ");
        parsed
    }

    /// Whether a request matches every number named.
    pub fn numbers_match(&self, kind: ForgeKind, number: u64) -> bool {
        self.numbers
            .iter()
            .all(|named| named.kind == kind && named.number == number)
    }
}

fn number(word: &str) -> Option<Number> {
    let (kind, digits) = if let Some(digits) = word.strip_prefix('!') {
        (ForgeKind::GitLab, digits)
    } else if let Some(digits) = word.strip_prefix('#') {
        (ForgeKind::GitHub, digits)
    } else {
        return None;
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Number {
        kind,
        number: digits.parse().ok()?,
    })
}

/// A web or clone URL of a GitHub or GitLab project. Web URLs may go on
/// past the project (`/-/merge_requests/5/diffs`, `/pull/12/files`,
/// `/tree/main`); a request among them is kept.
fn link(word: &str) -> Option<Link> {
    let web = word.starts_with("https://") || word.starts_with("http://");
    let clone = !web && (word.starts_with("ssh://") || (word.contains('@') && word.contains(':')));
    if !web && !clone {
        return None;
    }
    let word = word.trim_end_matches(['/', '#']);
    let word = word.split(['?', '#']).next().unwrap_or(word);

    let (url, request) = if web {
        split_web(word)?
    } else {
        (word.to_owned(), None)
    };
    let forge = remote::forge("origin", &url)?;
    let identity = remote::identity(&[Remote {
        name: "origin".into(),
        url: Some(url.clone()),
    }])?;
    let request = request.filter(|request| request.kind == forge.kind);
    let clone_url = if web {
        format!("git@{}:{}/{}.git", forge.host, forge.owner, forge.name)
    } else {
        url
    };
    Some(Link {
        identity,
        clone_url,
        request,
    })
}

/// The project part of a web URL, and the request it shows if any.
fn split_web(url: &str) -> Option<(String, Option<Number>)> {
    let (scheme, rest) = url.split_once("://")?;
    let mut segments: Vec<&str> = rest.split('/').collect();
    let mut request = None;
    // GitLab ends the project path with `/-/`.
    if let Some(dash) = segments.iter().position(|segment| *segment == "-") {
        if segments.get(dash + 1) == Some(&"merge_requests") {
            request = segments
                .get(dash + 2)
                .and_then(|number| number.parse().ok())
                .map(|number| Number {
                    kind: ForgeKind::GitLab,
                    number,
                });
        }
        segments.truncate(dash);
    } else if segments.len() > 3 {
        // GitHub: host/owner/name/<page>…
        if matches!(segments[3], "pull" | "pulls") {
            request = segments
                .get(4)
                .and_then(|number| number.parse().ok())
                .map(|number| Number {
                    kind: ForgeKind::GitHub,
                    number,
                });
        }
        if segments[0].contains("github") {
            segments.truncate(3);
        }
    }
    Some((format!("{scheme}://{}", segments.join("/")), request))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_numbers_leave_the_text() {
        let query = Query::parse("velocity !581 #12 !x");
        assert_eq!(query.text, "velocity !x");
        assert_eq!(
            query.numbers,
            [
                Number {
                    kind: ForgeKind::GitLab,
                    number: 581
                },
                Number {
                    kind: ForgeKind::GitHub,
                    number: 12
                },
            ]
        );
    }

    #[test]
    fn links_name_the_project_and_request() {
        let mr = Query::parse(
            "https://gitlab.com/broken-build-net/velocity-charts/-/merge_requests/581/diffs?tab=x",
        )
        .link
        .unwrap();
        assert_eq!(mr.identity, "gitlab.com/broken-build-net/velocity-charts");
        assert_eq!(
            mr.clone_url,
            "git@gitlab.com:broken-build-net/velocity-charts.git"
        );
        assert_eq!(
            mr.request,
            Some(Number {
                kind: ForgeKind::GitLab,
                number: 581
            })
        );

        let pr = Query::parse("https://github.com/o/r/pull/12/files")
            .link
            .unwrap();
        assert_eq!(pr.identity, "github.com/o/r");
        assert_eq!(pr.request.unwrap().number, 12);

        let tree = Query::parse("https://github.com/o/r/tree/main")
            .link
            .unwrap();
        assert_eq!(
            (tree.identity.as_str(), tree.request),
            ("github.com/o/r", None)
        );

        let nested = Query::parse("https://gitlab.com/g/sub/r").link.unwrap();
        assert_eq!(nested.identity, "gitlab.com/g/sub/r");

        let ssh = Query::parse("git@gitlab.com:g/r.git").link.unwrap();
        assert_eq!(ssh.identity, "gitlab.com/g/r");
        assert_eq!(ssh.clone_url, "git@gitlab.com:g/r.git");

        assert_eq!(Query::parse("https://example.com/o/r").link, None);
        assert_eq!(Query::parse("fix/foo").link, None);
    }
}
