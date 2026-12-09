//! A picker's connection to `git-yard serve`, over a pipe instead of SSH.

mod common;

use std::fs;
use std::time::Duration;

use common::Env;
use crossbeam_channel::unbounded;
use git_yard::core::config::Pick;
use git_yard::pick::engine::Event;
use git_yard::pick::hosts::{HostState, Hosts, Update};
use git_yard::pick::launch::Action;
use git_yard::pick::listing::{Listing, Target};

#[test]
fn a_host_lists_its_projects_and_switches_for_the_picker() {
    let env = Env::new();
    env.repo("app");
    let config = env.dir.path().join("config.toml");
    fs::write(
        &config,
        format!("roots = [{:?}]\n[pick]\nswitcher = \"git\"\n", env.root),
    )
    .unwrap();
    let pick = Pick {
        hosts: vec!["box".into()],
        connect: [
            "env",
            "GIT_CONFIG_GLOBAL=/dev/null",
            "GIT_CONFIG_NOSYSTEM=1",
            env!("CARGO_BIN_EXE_git-yard"),
            "--config",
            config.to_str().unwrap(),
            "serve",
        ]
        .map(String::from)
        .to_vec(),
        ..Pick::default()
    };
    let (updates, events) = unbounded();
    let hosts = Hosts::connect(&pick, &updates);
    let listed = || -> Listing {
        loop {
            match events.recv_timeout(Duration::from_secs(30)).unwrap() {
                Update::Event { host, event } => {
                    if let Event::Listed(listing) = *event {
                        assert_eq!(host.as_deref(), Some("box"));
                        return listing;
                    }
                }
                Update::Host {
                    state: HostState::Failed(error),
                    ..
                } => panic!("{error}"),
                _ => {}
            }
        }
    };

    let listing = listed();
    assert_eq!(listing.project.host.as_deref(), Some("box"));
    let main = listing.entries[0].target.clone();
    assert_eq!(main.branch(), Some("main"));

    let create = Action::Create {
        name: "feat".into(),
    };
    let switched = hosts
        .switch(&listing.project, &main, None, &create)
        .unwrap();
    assert_eq!(switched.path, env.root.join("app.feat"));
    assert!(switched.path.join("README").is_file());

    // The host reads the project again, so the picker sees the worktree.
    let branches: Vec<Option<String>> = listed()
        .entries
        .iter()
        .filter(|entry| matches!(entry.target, Target::Worktree { .. }))
        .map(|entry| entry.target.branch().map(str::to_owned))
        .collect();
    assert!(branches.contains(&Some("feat".into())), "{branches:?}");

    let taken = hosts.switch(&listing.project, &main, None, &create);
    assert!(taken.unwrap_err().to_string().starts_with("box: "));
}

#[test]
fn a_host_that_is_not_git_yard_fails_with_what_it_said() {
    let pick = Pick {
        hosts: vec!["box".into()],
        connect: ["sh", "-c", "echo no route to {host} >&2; exit 255"]
            .map(String::from)
            .to_vec(),
        ..Pick::default()
    };
    let (updates, events) = unbounded();
    let _hosts = Hosts::connect(&pick, &updates);
    loop {
        let update = events.recv_timeout(Duration::from_secs(30)).unwrap();
        if let Update::Host {
            state: HostState::Failed(error),
            ..
        } = update
        {
            assert_eq!(error, "no route to box");
            break;
        }
    }
}

#[test]
fn a_host_answers_for_requests_with_its_own_forge_cli() {
    let env = Env::new();
    let bin = env.dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let glab = bin.join("glab");
    // Only the host is signed in: the picker's machine has no glab at all.
    fs::write(
        &glab,
        r#"#!/bin/sh
case "$*" in
  "mr list --repo group/app "*) echo '[{"iid":581,"title":"Faster","author":{"username":"me"},"source_branch":"perf/x","source_project_id":1,"target_project_id":1}]' ;;
  "mr view 581 --repo group/app "*) echo '{"state":"opened","target_branch":"main","description":"body"}' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&glab, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let config = env.dir.path().join("config.toml");
    fs::write(&config, format!("roots = [{:?}]\n", env.root)).unwrap();
    let pick = Pick {
        hosts: vec!["box".into()],
        connect: [
            "env".to_owned(),
            format!("PATH={}:{}", bin.display(), std::env::var("PATH").unwrap()),
            env!("CARGO_BIN_EXE_git-yard").to_owned(),
            "--config".to_owned(),
            config.to_str().unwrap().to_owned(),
            "serve".to_owned(),
        ]
        .to_vec(),
        ..Pick::default()
    };
    let (updates, events) = unbounded();
    let hosts = Hosts::connect(&pick, &updates);
    let forge = git_yard::git::remote::forge("origin", "git@gitlab.com:group/app.git").unwrap();
    let identity = "gitlab.com/group/app";

    // Queries go only to a host that is up.
    loop {
        match events.recv_timeout(Duration::from_secs(30)).unwrap() {
            Update::Host {
                state: HostState::Ready,
                ..
            } => break,
            Update::Host {
                state: HostState::Failed(error),
                ..
            } => panic!("{error}"),
            _ => {}
        }
    }
    assert!(hosts.query_requests("box", identity, &forge));
    assert!(!hosts.query_requests("box", identity, &forge), "asked once");
    assert!(hosts.query_details("box", identity, &forge, 581));

    let (mut requests, mut details) = (None, None);
    while requests.is_none() || details.is_none() {
        if let Update::Event { host, event } = events.recv_timeout(Duration::from_secs(30)).unwrap()
        {
            assert_eq!(host.as_deref(), Some("box"));
            match *event {
                Event::Requests { identity: got, result } => {
                    assert_eq!(got, identity);
                    requests = Some(result.unwrap());
                }
                Event::Details { number, result, .. } => {
                    assert_eq!(number, 581);
                    details = Some(result.unwrap());
                }
                _ => {}
            }
        }
    }
    let requests = requests.unwrap();
    assert_eq!(requests.items.len(), 1);
    assert_eq!(requests.items[0].number, 581);
    assert_eq!(requests.items[0].branch, "perf/x");
    assert_eq!(details.unwrap().base.as_deref(), Some("main"));
}
