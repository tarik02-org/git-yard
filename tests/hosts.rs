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
