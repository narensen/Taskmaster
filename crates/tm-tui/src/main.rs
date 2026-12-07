//! `tm-tui`: native sub-10ms Rust terminal interface for Taskmaster.

use std::io::Read;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tm_tui::app::{Action, AppState, render_ui};
use tm_tui::client::{DaemonClient, SseHandle, SseMessage};
use tm_tui::render::{Buffer, DiffRenderer};
use tm_tui::terminal::{RawTerminal, decode_key, terminal_size};

struct CliArgs {
    url: Option<String>,
    token: Option<String>,
    project: Option<String>,
    run: Option<String>,
    once: bool,
}

fn parse_cli<I: IntoIterator<Item = String>>(iter: I) -> anyhow::Result<Option<CliArgs>> {
    let mut args = iter.into_iter();
    let mut out = CliArgs {
        url: None,
        token: None,
        project: None,
        run: None,
        once: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "tm-tui — Taskmaster interactive terminal UI\n\n\
                     USAGE:\n  tm-tui [--url <url>] [--token <token>] [--project <path>] [--run <id>] [--once]\n\n\
                     KEYS:\n  1-4 / Tab   Switch view (Runs, Transcript, Diff, Git)\n  \
                     j/k, ↑/↓    Navigate list or scroll\n  Enter       Open run & attach live SSE\n  \
                     a / d       Approve / Deny pending approval\n  n / N       Send steering note / Start new run\n  \
                     p           Switch project\n  c / r / q   Cancel / Refresh / Quit"
                );
                return Ok(None);
            }
            "--once" => out.once = true,
            "--url" => out.url = Some(args.next().context("--url requires a value")?),
            "--token" => out.token = Some(args.next().context("--token requires a value")?),
            "--project" => out.project = Some(args.next().context("--project requires a value")?),
            "--run" => out.run = Some(args.next().context("--run requires a value")?),
            other => bail!("unknown flag `{other}` (use --help)"),
        }
    }
    Ok(Some(out))
}

fn refresh_snapshot(client: &DaemonClient, state: &mut AppState) {
    match client.list_runs() {
        Ok(runs) => {
            state.runs = runs;
            if state.selected_idx >= state.runs.len() {
                state.selected_idx = state.runs.len().saturating_sub(1);
            }
        }
        Err(err) => state.status_message = format!("Daemon error: {err}"),
    }
    if let Ok(approvals) = client.list_approvals() {
        state.approvals = approvals;
    }
    if let Ok(projects) = client.list_projects() {
        state.projects = projects;
    }
    if let Ok(gs) = client.git_status() {
        state.git_status = Some(gs);
    }
    if let Some(id) = state.active_run().and_then(|r| r["id"].as_str()).map(str::to_string) {
        if let Ok(agents) = client.get_agents(&id) {
            state.agents = agents;
        }
        if let Ok(diff) = client.get_diff(&id) {
            state.diff_lines = diff.lines().map(str::to_string).collect();
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let Some(cli) = parse_cli(std::env::args().skip(1))? else {
        return Ok(());
    };
    let mut client = DaemonClient::discover(cli.url, cli.token, cli.project);
    let mut state = AppState::new(client.base_url.clone(), client.project.clone());
    if let Some(ref run_id) = cli.run {
        state.selected_run_id = Some(run_id.clone());
    }
    refresh_snapshot(&client, &mut state);

    if cli.once {
        let (w, h) = terminal_size();
        let mut buf = Buffer::new(w, h);
        render_ui(&state, &mut buf);
        print!("{}", buf.to_plain_text());
        return Ok(());
    }

    let _raw = RawTerminal::enter()?;
    let mut renderer = DiffRenderer::new();
    let (mut w, mut h) = terminal_size();
    let mut buf = Buffer::new(w, h);
    let mut sse_handle: Option<SseHandle> = None;
    let mut sse_rx: Option<tokio::sync::mpsc::UnboundedReceiver<SseMessage>> = None;

    if let Some(id) = state.active_run().and_then(|r| r["id"].as_str()).map(str::to_string) {
        let (handle, rx) = client.spawn_run_stream(&id, state.agents.len());
        sse_handle = Some(handle);
        sse_rx = Some(rx);
    }

    let mut last_poll = Instant::now();
    let mut stdin = std::io::stdin();
    let mut read_buf = [0u8; 32];

    loop {
        // Check terminal resize.
        let (nw, nh) = terminal_size();
        if nw != w || nh != h {
            w = nw;
            h = nh;
            buf.resize(w, h);
            renderer.invalidate();
        }

        // Drain any live SSE messages without blocking.
        if let Some(rx) = sse_rx.as_mut() {
            while let Ok(msg) = rx.try_recv() {
                state.apply_sse(msg);
            }
        }

        // Periodic lightweight background refresh (every 4s).
        if last_poll.elapsed() >= Duration::from_secs(4) {
            refresh_snapshot(&client, &mut state);
            last_poll = Instant::now();
        }

        render_ui(&state, &mut buf);
        renderer.flush(&buf, std::io::stdout())?;

        // Read key input (non-blocking 100ms VTIME under raw mode).
        let n = stdin.read(&mut read_buf).unwrap_or(0);
        if n > 0 {
            let mut off = 0;
            while off < n {
                let Some((key, used)) = decode_key(&read_buf[off..n]) else {
                    break;
                };
                off += used;
                match state.handle_key(key) {
                    Action::None => {}
                    Action::Quit => return Ok(()),
                    Action::Refresh => {
                        refresh_snapshot(&client, &mut state);
                        state.status_message = "Refreshed".into();
                    }
                    Action::SelectRun(id) => {
                        if let Some(old) = sse_handle.take() {
                            old.close();
                        }
                        if let Ok(agents) = client.get_agents(&id) {
                            state.agents = agents;
                        }
                        if let Ok(diff) = client.get_diff(&id) {
                            state.diff_lines = diff.lines().map(str::to_string).collect();
                        }
                        let (handle, rx) = client.spawn_run_stream(&id, state.agents.len());
                        sse_handle = Some(handle);
                        sse_rx = Some(rx);
                        state.status_message = format!("Streaming run `{id}`");
                    }
                    Action::ApproveFirst => {
                        if let Some(id) = state.approvals.first().and_then(|a| a["id"].as_str()) {
                            let res = client.decide_approval(id, true);
                            state.status_message = match res {
                                Ok(_) => format!("Approved {id}"),
                                Err(e) => format!("Approve failed: {e}"),
                            };
                            refresh_snapshot(&client, &mut state);
                        }
                    }
                    Action::DenyFirst => {
                        if let Some(id) = state.approvals.first().and_then(|a| a["id"].as_str()) {
                            let res = client.decide_approval(id, false);
                            state.status_message = match res {
                                Ok(_) => format!("Denied {id}"),
                                Err(e) => format!("Deny failed: {e}"),
                            };
                            refresh_snapshot(&client, &mut state);
                        }
                    }
                    Action::ApproveSelectedRun(id) => {
                        let res = client.approve_run(&id);
                        state.status_message = match res {
                            Ok(_) => format!("Approved plan for {id}"),
                            Err(e) => format!("Approve failed: {e}"),
                        };
                        refresh_snapshot(&client, &mut state);
                    }
                    Action::CancelSelectedRun(id) => {
                        let res = client.cancel_run(&id);
                        state.status_message = match res {
                            Ok(_) => format!("Cancelling {id}"),
                            Err(e) => format!("Cancel failed: {e}"),
                        };
                        refresh_snapshot(&client, &mut state);
                    }
                    Action::SendNote { run_id, text } => {
                        let res = client.send_note(&run_id, &text);
                        state.status_message = match res {
                            Ok(_) => format!("Sent note to {run_id}"),
                            Err(e) => format!("Note failed: {e}"),
                        };
                        refresh_snapshot(&client, &mut state);
                    }
                    Action::CreateRun(prompt) => {
                        let res = client.create_run(&prompt);
                        state.status_message = match res {
                            Ok(v) => format!("Started run {}", v["id"].as_str().unwrap_or("")),
                            Err(e) => format!("Create run failed: {e}"),
                        };
                        refresh_snapshot(&client, &mut state);
                    }
                    Action::SwitchProject(path) => {
                        client.project = Some(path.clone());
                        refresh_snapshot(&client, &mut state);
                        state.status_message = format!("Switched project to {path}");
                    }
                }
            }
        }
    }
}
