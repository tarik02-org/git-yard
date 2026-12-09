//! `git-yard serve`: this machine's projects for a picker elsewhere, as
//! messages on stdout answering calls on stdin until stdin closes.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsFd;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use anyhow::{Context, Result};

use crate::git::open::{GitContext, Registry};
use crate::git::process::Supervisor;
use crate::pick::engine::{Control, Engine, Event};
use crate::pick::launch;
use crate::pick::protocol::{Call, Message, Method, PROTOCOL};

use super::Session;
use super::exit;

/// Moves the conversation off the standard streams, which every command
/// we run inherits: none may read a call or write between two messages.
/// They get an empty stdin, and their stdout joins stderr.
fn take_streams() -> io::Result<(File, File)> {
    let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let null = File::open("/dev/null")?;
    // SAFETY: dup2 on descriptors this process owns; nothing else reads
    // or writes the standard streams yet.
    unsafe {
        use std::os::fd::AsRawFd;
        if libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO) == -1
            || libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((input, output))
}

pub(crate) fn run(session: &Session) -> Result<ExitCode> {
    let (input, output) = take_streams().context("taking over stdin and stdout")?;
    let output = Arc::new(Mutex::new(output));
    let send = move |message: &Message| {
        let Ok(mut line) = serde_json::to_vec(message) else {
            return;
        };
        line.push(b'\n');
        // A picker that went away closes stdin too, which ends the loop.
        let _ = output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_all(&line);
    };
    send(&Message::Hello {
        protocol: PROTOCOL,
        version: env!("CARGO_PKG_VERSION").into(),
    });

    let supervisor = Arc::new(Supervisor::default());
    let registry = Arc::new(Registry::new(GitContext::default()));
    let engine = Arc::new(Engine::start(
        session.config.clone(),
        registry,
        supervisor.clone(),
        {
            let send = send.clone();
            move |event| send(&Message::Event(event))
        },
    ));

    for line in BufReader::new(input).lines() {
        let line = line.context("reading a call")?;
        let Call { id, method } = serde_json::from_str(&line).context("decoding a call")?;
        match method {
            Method::Fetch { project } => {
                if !engine.fetch(&project) {
                    send(&Message::Event(Event::Fetched {
                        repo: project.repo,
                        error: None,
                    }));
                }
            }
            Method::Requests { identity, forge } => {
                engine.query_upstream(identity, forge);
            }
            Method::Clone {
                identity,
                url,
                like,
            } => {
                engine.start_clone(identity, url, like);
            }
            Method::Details {
                identity,
                forge,
                number,
            } => {
                engine.query_details(&identity, &forge, number);
            }
            Method::Switch {
                project,
                target,
                request,
                action,
            } => {
                let (config, engine, supervisor, send) = (
                    session.config.clone(),
                    engine.clone(),
                    supervisor.clone(),
                    send.clone(),
                );
                thread::spawn(move || {
                    // The repository is about to change; a fetch of it
                    // must not run meanwhile.
                    supervisor.kill_tagged(&project.repo);
                    let result = launch::switch(
                        &config.pick,
                        &project,
                        &target,
                        request.as_deref(),
                        &action,
                    )
                    .map_err(|error| format!("{error:#}"));
                    let switched = result.is_ok();
                    send(&Message::Result { id, result });
                    if switched {
                        engine.relist(&project.repo);
                    }
                });
            }
        }
    }
    supervisor.shutdown();
    Ok(exit::code(exit::OK))
}
