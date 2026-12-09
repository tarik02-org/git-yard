//! Picker rendering. Records which rows the frame showed, so input acts on
//! what the user saw.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row as TableRow, Table};
use unicode_width::UnicodeWidthStr;

use crate::core::format::{self, truncate_end};
use crate::pick::engine::Control;
use crate::pick::forge::Details;
use crate::pick::hosts::HostState;
use crate::pick::listing::Target;
use crate::pick::rank::{Group, Hit, Item, request_text};
use crate::ui::input::follow;
use crate::ui::pick_app::PickApp;

use super::widgets::text_input;

/// Rows of the details pane, below its border.
const DETAILS: u16 = 5;
/// Shorter terminals keep every row for the list.
const DETAILS_FROM_HEIGHT: u16 = 18;

pub fn draw<C: Control>(app: &mut PickApp<C>, frame: &mut Frame) {
    let details_height = if frame.area().height >= DETAILS_FROM_HEIGHT {
        DETAILS + 1
    } else {
        0
    };
    let [header, input, list, details, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(details_height),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    app.list_area = list;

    frame.render_widget(Paragraph::new(header_line(app)), header);
    draw_input(app, frame, input);
    draw_list(app, frame, list);
    if details_height > 0 {
        let block = Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().add_modifier(Modifier::DIM));
        let lines = details_lines(app, usize::from(details.width));
        frame.render_widget(Paragraph::new(lines).block(block), details);
    }
    frame.render_widget(Paragraph::new(footer_line(app)), footer);
}

fn host_name(host: &Option<String>) -> &str {
    host.as_deref().unwrap_or("local")
}

fn header_line<C: Control>(app: &PickApp<C>) -> Line<'static> {
    let mut spans = vec![Span::from("git-yard pick").bold(), Span::from("  ")];
    let projects = format!("{} projects", app.groups.len());
    if app.discovery_done {
        spans.push(Span::from(projects));
    } else {
        spans.push(Span::from(format!("discovering… {projects}")).cyan());
    }
    spans.push(Span::from(format!(" · {} shown", app.results.len())).dim());
    for (host, state) in &app.hosts {
        spans.push(Span::from(" · ").dim());
        spans.push(match state {
            HostState::Connecting => Span::from(format!("{host}…")).cyan(),
            HostState::Ready => Span::from(host.clone()).green(),
            HostState::Failed(_) => Span::from(format!("{host} ✗")).red(),
        });
    }
    if !app.fetching.is_empty() {
        spans.push(Span::from(format!(" · fetching {}", app.fetching.len())).cyan());
    }
    if !app.querying.is_empty() {
        spans.push(Span::from(format!(" · requests {}", app.querying.len())).cyan());
    }
    if !app.errors.is_empty() {
        spans.push(Span::from(format!(" · {} errors", app.errors.len())).red());
    }
    Line::from(spans)
}

fn draw_input<C: Control>(app: &PickApp<C>, frame: &mut Frame, area: Rect) {
    if let Some(name) = &app.prompt {
        let base = app
            .selected_item()
            .map(Item::branch_text)
            .unwrap_or_default();
        let prefix = Line::from(format!("new branch from {base}: ")).yellow();
        text_input(frame, area, prefix, name);
    } else {
        let mut spans = Vec::new();
        if let Some(scope) = &app.scope {
            let scope = match app.group(scope) {
                Some(group) if group.hosts.len() > 1 || group.active.is_some() => {
                    format!("[{} @{}] ", group.label, host_name(&group.active))
                }
                Some(group) => format!("[{}] ", group.label),
                None => format!("[{scope}] "),
            };
            spans.push(Span::from(scope).cyan());
        }
        spans.push(Span::from("> ").bold());
        text_input(frame, area, Line::from(spans), &app.query);
    }
}

fn footer_line<C: Control>(app: &PickApp<C>) -> Line<'static> {
    if let Some(menu) = &app.menu {
        let mut spans = vec![Span::from("open with ").yellow()];
        for (index, opener) in menu.openers.iter().enumerate() {
            let name = opener.as_deref().unwrap_or("default");
            let label = Span::from(format!(" {} {name} ", index + 1));
            spans.push(if index == menu.cursor {
                label.reversed()
            } else {
                label
            });
        }
        spans.push(Span::from(" · enter open · esc cancel").dim());
        return Line::from(spans);
    }
    if let Some(message) = app.toast.current() {
        return Line::from(Span::from(message.to_owned()).yellow());
    }
    if app.prompt.is_some() {
        return Line::from("enter create worktree · esc cancel").dim();
    }
    let last_error = app
        .errors
        .last()
        .map(|error| format!(" · last error: {error}"));
    let keys = match app.selected() {
        None if app.clone_offer().is_some() => "enter clone · esc back",
        Some(Hit::Group(_)) => "enter project · esc back",
        _ if app.config.pick.hosts.is_empty() => {
            "enter open · ctrl-x open with · alt-enter print path · ctrl-o new branch · tab project · esc back"
        }
        _ => {
            "enter open · ctrl-x open with · ctrl-o new branch · ctrl-t host · tab project · esc back"
        }
    };
    Line::from(vec![
        Span::from(keys).dim(),
        Span::from(last_error.unwrap_or_default()).red().dim(),
    ])
}

fn marker(target: &Target) -> (&'static str, Color) {
    match target {
        Target::Worktree { .. } => ("●", Color::Green),
        Target::Local { .. } => ("○", Color::Reset),
        Target::Remote { .. } => ("◌", Color::Blue),
        Target::Request { .. } => ("◇", Color::Magenta),
    }
}

fn group_hosts(group: &Group) -> String {
    group
        .hosts
        .iter()
        .map(host_name)
        .collect::<Vec<_>>()
        .join(",")
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn group_info(group: &Group) -> String {
    let mut info = plural(group.worktrees, "worktree");
    if group.requests > 0 {
        info.push_str(&format!(" · {}", plural(group.requests, "request")));
    }
    info
}

fn draw_list<C: Control>(app: &mut PickApp<C>, frame: &mut Frame, area: Rect) {
    if app.results.is_empty() {
        app.drawn.clear();
        let line = if let Some(identity) = &app.cloning {
            Line::from(format!("cloning {identity}…")).cyan()
        } else if let Some(offer) = app.clone_offer() {
            let place = match (&offer.like, &offer.host) {
                (Some(like), host) => format!(" next to {} on {}", like.display(), host_name(host)),
                (None, host) => format!(" on {}", host_name(host)),
            };
            Line::from(vec![
                Span::from("+ ").green().bold(),
                Span::from(format!("clone {}", offer.identity)).bold(),
                Span::from(place).dim(),
            ])
        } else {
            Line::default()
        };
        frame.render_widget(Paragraph::new(line), area);
        return;
    }
    let height = usize::from(area.height);
    app.offset = follow(app.offset, app.cursor, height, app.results.len(), 0);
    let start = app.offset.min(app.results.len());
    let shown: Vec<Hit> = app.results[start..].iter().take(height).copied().collect();
    let with_hosts = !app.config.pick.hosts.is_empty();

    // Widths follow the longest content among the first rows of the
    // ranking, so they stay put while scrolling.
    let (mut project_width, mut host_width, mut branch_width) = (0, 0, 0);
    for &hit in app.results.iter().take(500) {
        let (project, host, branch) = match hit {
            Hit::Group(index) => {
                let group = &app.groups[index];
                (
                    group.label.width(),
                    group_hosts(group).width(),
                    group.latest.as_deref().map_or(0, str::width),
                )
            }
            Hit::Item(index) => {
                let item = &app.items[index];
                (
                    item.project.label.width(),
                    host_name(&item.project.host).width(),
                    item.branch_text().width(),
                )
            }
        };
        project_width = project_width.max(project);
        host_width = host_width.max(host);
        branch_width = branch_width.max(branch);
    }
    let host_width = if with_hosts {
        host_width.clamp(5, 20)
    } else {
        0
    };
    let spacing = if with_hosts { 4 } else { 3 };
    let available = usize::from(area.width).saturating_sub(2 + 5 + spacing + host_width);
    let project_width = project_width.clamp(8, 30).min(available * 3 / 10);
    let branch_width = branch_width.clamp(8, 45).min(available * 35 / 100);
    let info_width = available.saturating_sub(project_width + branch_width);

    let rows: Vec<TableRow> = shown
        .iter()
        .enumerate()
        .map(|(row, &hit)| {
            let style = if start + row == app.cursor {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let (marker, project, host, branch, info, time) = match hit {
                Hit::Group(index) => {
                    let group = &app.groups[index];
                    (
                        Cell::from("▸").fg(Color::Yellow),
                        Cell::from(truncate_end(&group.label, project_width)).bold(),
                        group_hosts(group),
                        Cell::from(truncate_end(
                            group.latest.as_deref().unwrap_or_default(),
                            branch_width,
                        ))
                        .dim(),
                        group_info(group),
                        group.time,
                    )
                }
                Hit::Item(index) => {
                    let item = &app.items[index];
                    let (sign, color) = marker(&item.target);
                    let mut branch = Cell::from(truncate_end(&item.branch_text(), branch_width));
                    if item.base {
                        branch = branch.bold();
                    }
                    (
                        Cell::from(sign).fg(color),
                        Cell::from(truncate_end(&item.project.label, project_width)),
                        host_name(&item.project.host).to_owned(),
                        branch,
                        item.info_text(),
                        item.time,
                    )
                }
            };
            let age = time.map_or(String::new(), |time| format::age(app.now - time));
            let mut cells = vec![marker, project];
            if with_hosts {
                cells.push(Cell::from(truncate_end(&host, host_width)).cyan().dim());
            }
            cells.extend([
                branch,
                Cell::from(truncate_end(&info, info_width)).dim(),
                Cell::from(age).dim(),
            ]);
            TableRow::new(cells).style(style)
        })
        .collect();
    let mut widths = vec![
        Constraint::Length(1),
        Constraint::Length(project_width as u16),
    ];
    if with_hosts {
        widths.push(Constraint::Length(host_width as u16));
    }
    widths.extend([
        Constraint::Length(branch_width as u16),
        Constraint::Length(info_width as u16),
        Constraint::Length(4),
    ]);
    frame.render_widget(Table::new(rows, widths).column_spacing(1), area);

    app.drawn = shown
        .iter()
        .map(|&hit| app.key_of(hit).to_owned())
        .collect();
}

/// What the pane says about the row under the cursor: a project's open
/// requests, a request's details, or where a target is.
fn details_lines<C: Control>(app: &PickApp<C>, width: usize) -> Vec<Line<'static>> {
    let line = |text: &str| Line::from(truncate_end(text, width));
    match app.selected() {
        None => Vec::new(),
        Some(Hit::Group(index)) => {
            let group = &app.groups[index];
            let mut lines = vec![
                line(&format!("{} · {}", group.label, group.identity)).bold(),
                line(&format!(
                    "on {} · {}",
                    group_hosts(group),
                    group_info(group)
                ))
                .dim(),
            ];
            match app.requests.get(&*group.identity) {
                Some(requests) => {
                    let mut items: Vec<_> = requests.items.iter().collect();
                    items.sort_by_key(|request| std::cmp::Reverse(request.updated_at));
                    lines.extend(
                        items
                            .into_iter()
                            .take(usize::from(DETAILS) - 2)
                            .map(|request| line(&request_text(&requests.forge, request))),
                    );
                }
                None if app.querying.contains(&*group.identity) => {
                    lines.push(line("loading requests…").cyan());
                }
                None => {}
            }
            lines
        }
        Some(Hit::Item(index)) => {
            let item = &app.items[index];
            let host = host_name(&item.project.host);
            let Some((forge, request)) = &item.request else {
                let place = match &item.target {
                    Target::Worktree { path, .. } => format!("{host}:{}", path.display()),
                    _ => format!("no worktree yet; enter makes one on {host}"),
                };
                return vec![
                    line(&format!("{} · {}", item.branch_text(), item.project.label)).bold(),
                    line(&place).dim(),
                    line(item.subject.as_deref().unwrap_or_default()),
                ];
            };
            let mut lines = vec![line(&request_text(forge, request)).bold()];
            let key = (item.identity.to_string(), request.number);
            match app.details.get(&key) {
                Some(Ok(details)) => {
                    lines.push(line(&details_summary(details)).dim());
                    lines.extend(
                        details
                            .body
                            .lines()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .take(usize::from(DETAILS) - 2)
                            .map(line),
                    );
                }
                Some(Err(error)) => lines.push(line(error).red()),
                None if app.loading.contains(&key) => lines.push(line("loading…").cyan()),
                None => {}
            }
            lines
        }
    }
}

fn details_summary(details: &Details) -> String {
    let mut parts = vec![details.state.clone()];
    parts.extend(details.base.iter().map(|base| format!("→ {base}")));
    parts.extend(details.review.clone());
    parts.extend(
        details
            .checks
            .iter()
            .map(|checks| format!("checks {checks}")),
    );
    match (details.additions, details.deletions, details.files) {
        (Some(additions), Some(deletions), files) => {
            let files = files.map_or(String::new(), |files| {
                format!(" in {}", plural(files as usize, "file"))
            });
            parts.push(format!("+{additions} −{deletions}{files}"));
        }
        (_, _, Some(files)) => parts.push(plural(files as usize, "file")),
        _ => {}
    }
    parts.extend(
        details
            .comments
            .map(|comments| plural(comments as usize, "comment")),
    );
    parts.extend(details.labels.iter().cloned());
    parts.join(" · ")
}
