//! Interactive state machine and monochrome layout renderer for `tm-tui`.

use serde_json::Value;

use crate::client::SseMessage;
use crate::render::{Buffer, Style};
use crate::terminal::Key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Runs,
    Transcript,
    Diff,
    Git,
}

impl Tab {
    pub fn next(self) -> Self {
        match self {
            Self::Runs => Self::Transcript,
            Self::Transcript => Self::Diff,
            Self::Diff => Self::Git,
            Self::Git => Self::Runs,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Runs => "1:Runs",
            Self::Transcript => "2:Transcript",
            Self::Diff => "3:Diff",
            Self::Git => "4:Git",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    ComposeNote,
    NewRun,
    ProjectPicker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Refresh,
    SelectRun(String),
    ApproveFirst,
    DenyFirst,
    ApproveSelectedRun(String),
    CancelSelectedRun(String),
    SendNote { run_id: String, text: String },
    CreateRun(String),
    SwitchProject(String),
}

pub struct AppState {
    pub daemon_url: String,
    pub project: Option<String>,
    pub tab: Tab,
    pub input_mode: InputMode,
    pub input_buf: String,
    pub runs: Vec<Value>,
    pub selected_idx: usize,
    pub selected_run_id: Option<String>,
    pub agents: Vec<Value>,
    pub diff_lines: Vec<String>,
    pub approvals: Vec<Value>,
    pub projects: Vec<Value>,
    pub project_cursor: usize,
    pub git_status: Option<Value>,
    pub scroll: usize,
    pub status_message: String,
}

impl AppState {
    pub fn new(daemon_url: String, project: Option<String>) -> Self {
        Self {
            daemon_url,
            project,
            tab: Tab::Runs,
            input_mode: InputMode::Normal,
            input_buf: String::new(),
            runs: Vec::new(),
            selected_idx: 0,
            selected_run_id: None,
            agents: Vec::new(),
            diff_lines: Vec::new(),
            approvals: Vec::new(),
            projects: Vec::new(),
            project_cursor: 0,
            git_status: None,
            scroll: 0,
            status_message: "Connected · press ? or 1-4 to switch views".into(),
        }
    }

    pub fn active_run(&self) -> Option<&Value> {
        if let Some(ref id) = self.selected_run_id
            && let Some(found) = self.runs.iter().find(|r| r["id"].as_str() == Some(id.as_str()))
        {
            return Some(found);
        }
        self.runs.get(self.selected_idx)
    }

    pub fn apply_sse(&mut self, msg: SseMessage) {
        match msg {
            SseMessage::Agent(entry) => {
                self.agents.push(entry);
                if self.agents.len() > 500 {
                    let drop_n = self.agents.len() - 500;
                    self.agents.drain(0..drop_n);
                }
            }
            SseMessage::Event { .. } => {
                self.status_message = "Live event received".into();
            }
            SseMessage::Idle(phase) => {
                self.status_message = format!("Run idle ({phase})");
            }
            SseMessage::Error(err) => {
                self.status_message = format!("Stream: {err}");
            }
        }
    }

    pub fn handle_key(&mut self, key: Key) -> Action {
        if matches!(key, Key::Ctrl('c')) {
            return Action::Quit;
        }
        match self.input_mode {
            InputMode::ComposeNote | InputMode::NewRun => match key {
                Key::Esc => {
                    self.input_mode = InputMode::Normal;
                    self.input_buf.clear();
                    Action::None
                }
                Key::Backspace => {
                    self.input_buf.pop();
                    Action::None
                }
                Key::Enter => {
                    let text = self.input_buf.trim().to_string();
                    let mode = self.input_mode;
                    self.input_mode = InputMode::Normal;
                    self.input_buf.clear();
                    if text.is_empty() {
                        return Action::None;
                    }
                    if mode == InputMode::NewRun {
                        Action::CreateRun(text)
                    } else if let Some(run_id) = self
                        .active_run()
                        .and_then(|r| r["id"].as_str())
                        .map(str::to_string)
                    {
                        Action::SendNote { run_id, text }
                    } else {
                        self.status_message = "No run selected".into();
                        Action::None
                    }
                }
                Key::Char(ch) => {
                    self.input_buf.push(ch);
                    Action::None
                }
                _ => Action::None,
            },
            InputMode::ProjectPicker => match key {
                Key::Esc => {
                    self.input_mode = InputMode::Normal;
                    Action::None
                }
                Key::Up | Key::Char('k') => {
                    self.project_cursor = self.project_cursor.saturating_sub(1);
                    Action::None
                }
                Key::Down | Key::Char('j') => {
                    if self.project_cursor + 1 < self.projects.len() {
                        self.project_cursor += 1;
                    }
                    Action::None
                }
                Key::Enter => {
                    self.input_mode = InputMode::Normal;
                    if let Some(path) = self
                        .projects
                        .get(self.project_cursor)
                        .and_then(|p| p["path"].as_str())
                        .map(str::to_string)
                    {
                        self.project = Some(path.clone());
                        return Action::SwitchProject(path);
                    }
                    Action::None
                }
                _ => Action::None,
            },
            InputMode::Normal => match key {
                Key::Char('q') => Action::Quit,
                Key::Tab => {
                    self.tab = self.tab.next();
                    self.scroll = 0;
                    Action::None
                }
                Key::Char('1') => {
                    self.tab = Tab::Runs;
                    self.scroll = 0;
                    Action::None
                }
                Key::Char('2') => {
                    self.tab = Tab::Transcript;
                    self.scroll = 0;
                    Action::None
                }
                Key::Char('3') => {
                    self.tab = Tab::Diff;
                    self.scroll = 0;
                    Action::None
                }
                Key::Char('4') => {
                    self.tab = Tab::Git;
                    self.scroll = 0;
                    Action::None
                }
                Key::Up | Key::Char('k') => {
                    if self.tab == Tab::Runs {
                        self.selected_idx = self.selected_idx.saturating_sub(1);
                    } else {
                        self.scroll = self.scroll.saturating_sub(1);
                    }
                    Action::None
                }
                Key::Down | Key::Char('j') => {
                    if self.tab == Tab::Runs {
                        if self.selected_idx + 1 < self.runs.len() {
                            self.selected_idx += 1;
                        }
                    } else {
                        self.scroll = self.scroll.saturating_add(1);
                    }
                    Action::None
                }
                Key::Enter => {
                    if let Some(id) = self
                        .runs
                        .get(self.selected_idx)
                        .and_then(|r| r["id"].as_str())
                        .map(str::to_string)
                    {
                        self.selected_run_id = Some(id.clone());
                        if self.tab == Tab::Runs {
                            self.tab = Tab::Transcript;
                        }
                        self.scroll = 0;
                        return Action::SelectRun(id);
                    }
                    Action::None
                }
                Key::Char('a') => {
                    if !self.approvals.is_empty() {
                        Action::ApproveFirst
                    } else if let Some(run) = self.active_run()
                        && run["phase"] == "awaiting_approval"
                        && let Some(id) = run["id"].as_str()
                    {
                        Action::ApproveSelectedRun(id.to_string())
                    } else {
                        Action::None
                    }
                }
                Key::Char('d') => {
                    if !self.approvals.is_empty() {
                        Action::DenyFirst
                    } else {
                        Action::None
                    }
                }
                Key::Char('c') => {
                    if let Some(id) = self.active_run().and_then(|r| r["id"].as_str()) {
                        Action::CancelSelectedRun(id.to_string())
                    } else {
                        Action::None
                    }
                }
                Key::Char('n') => {
                    self.input_mode = InputMode::ComposeNote;
                    self.input_buf.clear();
                    Action::None
                }
                Key::Char('N') => {
                    self.input_mode = InputMode::NewRun;
                    self.input_buf.clear();
                    Action::None
                }
                Key::Char('p') => {
                    self.input_mode = InputMode::ProjectPicker;
                    self.project_cursor = 0;
                    Action::None
                }
                Key::Char('r') => Action::Refresh,
                _ => Action::None,
            },
        }
    }
}

pub fn render_ui(state: &AppState, buf: &mut Buffer) {
    buf.clear();
    let w = buf.width;
    let h = buf.height;
    if w < 24 || h < 8 {
        buf.set_str(0, 0, w, "Terminal too small", Style::bold());
        return;
    }

    // Row 0: Monochrome header strip.
    buf.fill_row(0, 0, w, Style::inverse());
    let proj_label = state
        .project
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .unwrap_or("default");
    let header = format!(
        " TASKMASTER TUI  │  {}  │  {}  │  approvals: {} ",
        proj_label,
        state.daemon_url,
        state.approvals.len()
    );
    buf.set_str(0, 0, w, &header, Style::inverse());

    // Row 1: Tab strip.
    let mut tab_x = 1u16;
    for tab in [Tab::Runs, Tab::Transcript, Tab::Diff, Tab::Git] {
        let label = format!(" {} ", tab.label());
        let style = if tab == state.tab { Style::inverse() } else { Style::muted() };
        buf.set_str(tab_x, 1, w.saturating_sub(tab_x), &label, style);
        tab_x = tab_x.saturating_add(label.len() as u16 + 1);
    }

    // Body region: rows 2..h-2.
    let body_y = 2u16;
    let body_h = h.saturating_sub(4);
    let left_w = (w / 3).clamp(24, 42);
    let right_x = left_w;
    let right_w = w.saturating_sub(left_w);

    // Left pane: Runs list + pending approval alert.
    buf.draw_box(0, body_y, left_w, body_h, "Runs", Style::muted());
    let inner_w = left_w.saturating_sub(2);
    let mut row = body_y + 1;
    let max_row = body_y + body_h - 1;

    if !state.approvals.is_empty() && row < max_row {
        let first = &state.approvals[0];
        let tool = first["tool"].as_str().unwrap_or("tool");
        buf.set_str(
            1,
            row,
            inner_w,
            &format!("! APPROVAL: {tool} [a/d]"),
            Style::yellow(),
        );
        row += 1;
    }

    for (idx, run) in state.runs.iter().enumerate() {
        if row >= max_row {
            break;
        }
        let id = run["id"].as_str().unwrap_or("run");
        let phase = run["phase"].as_str().unwrap_or("idle");
        let active = run["active"].as_bool().unwrap_or(false);
        let needs = run["needs_you"].as_bool().unwrap_or(false);
        let mark = if active { "*" } else if needs { "!" } else { " " };
        let line = format!("{mark} {id} · {phase}");
        let style = if idx == state.selected_idx {
            Style::inverse()
        } else if needs {
            Style::yellow()
        } else if phase == "done" {
            Style::green()
        } else if phase == "failed" {
            Style::red()
        } else {
            Style::normal()
        };
        buf.set_str(1, row, inner_w, &line, style);
        row += 1;
    }

    // Right pane: active view (or project picker modal).
    let right_title = match state.input_mode {
        InputMode::ProjectPicker => "Select Project (Enter)",
        _ => match state.tab {
            Tab::Runs => "Run Overview",
            Tab::Transcript => "Live Transcript (SSE)",
            Tab::Diff => "Diff",
            Tab::Git => "Git Workbench Status",
        },
    };
    buf.draw_box(right_x, body_y, right_w, body_h, right_title, Style::muted());
    let rw = right_w.saturating_sub(2);
    let rx = right_x + 1;
    let mut ry = body_y + 1;

    if state.input_mode == InputMode::ProjectPicker {
        for (idx, p) in state.projects.iter().enumerate() {
            if ry >= max_row {
                break;
            }
            let name = p["name"].as_str().unwrap_or("repo");
            let active_runs = p["active_runs"].as_u64().unwrap_or(0);
            let label = if active_runs > 0 {
                format!("{name} ({active_runs} active)")
            } else {
                name.to_string()
            };
            let st = if idx == state.project_cursor { Style::inverse() } else { Style::normal() };
            buf.set_str(rx, ry, rw, &label, st);
            ry += 1;
        }
    } else {
        match state.tab {
            Tab::Runs => {
                if let Some(run) = state.active_run() {
                    let lines = [
                        format!("ID:      {}", run["id"].as_str().unwrap_or("-")),
                        format!("Phase:   {} ({})", run["phase"].as_str().unwrap_or("-"), run["state_reason"].as_str().unwrap_or("")),
                        format!("Branch:  {}", run["branch"].as_str().unwrap_or("local")),
                        format!("Prompt:  {}", run["prompt_head"].as_str().unwrap_or("-")),
                        format!(
                            "Spend:   ${:.3}",
                            run["spent"]["cost_usd"].as_f64().unwrap_or(0.0)
                        ),
                    ];
                    for line in lines {
                        if ry >= max_row {
                            break;
                        }
                        buf.set_str(rx, ry, rw, &line, Style::normal());
                        ry += 1;
                    }
                    if let Some(pages) = run["pages"].as_array()
                        && ry + 1 < max_row
                    {
                        ry += 1;
                        buf.set_str(rx, ry, rw, "Pages:", Style::bold());
                        ry += 1;
                        for page in pages {
                            if ry >= max_row {
                                break;
                            }
                            let pid = page["id"].as_str().unwrap_or("page");
                            let pst = page["state"].as_str().unwrap_or("-");
                            let st = if pst == "passed" {
                                Style::green()
                            } else if pst == "failed" {
                                Style::red()
                            } else {
                                Style::muted()
                            };
                            buf.set_str(rx, ry, rw, &format!("  {pid:<20} {pst}"), st);
                            ry += 1;
                        }
                    }
                } else {
                    buf.set_str(rx, ry, rw, "No runs yet. Press N to start a run.", Style::muted());
                }
            }
            Tab::Transcript => {
                let start = state.scroll.min(state.agents.len().saturating_sub(1));
                for entry in state.agents.iter().skip(start) {
                    if ry >= max_row {
                        break;
                    }
                    let role = entry["agent"]["role"].as_str().unwrap_or("agent");
                    let kind = entry["kind"].as_str().unwrap_or("msg");
                    let text = entry["text"]
                        .as_str()
                        .or_else(|| entry["command"].as_str())
                        .or_else(|| entry["output"].as_str())
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("");
                    buf.set_str(rx, ry, rw, &format!("[{role}:{kind}] {text}"), Style::normal());
                    ry += 1;
                }
            }
            Tab::Diff => {
                let start = state.scroll.min(state.diff_lines.len().saturating_sub(1));
                for line in state.diff_lines.iter().skip(start) {
                    if ry >= max_row {
                        break;
                    }
                    let style = if line.starts_with('+') && !line.starts_with("+++") {
                        Style::green()
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        Style::red()
                    } else if line.starts_with("@@") || line.starts_with("diff ") {
                        Style::bold()
                    } else {
                        Style::muted()
                    };
                    buf.set_str(rx, ry, rw, line, style);
                    ry += 1;
                }
            }
            Tab::Git => {
                if let Some(ref gs) = state.git_status {
                    let br = gs["branch"].as_str().unwrap_or("(detached)");
                    buf.set_str(rx, ry, rw, &format!("Branch: {br}"), Style::bold());
                    ry += 1;
                    for (label, key, st) in [
                        ("Staged", "staged", Style::green()),
                        ("Unstaged", "unstaged", Style::yellow()),
                        ("Conflicted", "conflicted", Style::red()),
                    ] {
                        if let Some(arr) = gs[key].as_array()
                            && !arr.is_empty()
                            && ry < max_row
                        {
                            buf.set_str(rx, ry, rw, &format!("{label} ({}):", arr.len()), st);
                            ry += 1;
                            for item in arr {
                                if ry >= max_row {
                                    break;
                                }
                                let p = item["path"].as_str().or_else(|| item.as_str()).unwrap_or("");
                                buf.set_str(rx, ry, rw, &format!("  {p}"), Style::normal());
                                ry += 1;
                            }
                        }
                    }
                    if let Some(arr) = gs["untracked"].as_array()
                        && !arr.is_empty()
                        && ry < max_row
                    {
                        buf.set_str(rx, ry, rw, &format!("Untracked ({}):", arr.len()), Style::muted());
                        ry += 1;
                        for item in arr {
                            if ry >= max_row {
                                break;
                            }
                            buf.set_str(rx, ry, rw, &format!("  {}", item.as_str().unwrap_or("")), Style::muted());
                            ry += 1;
                        }
                    }
                } else {
                    buf.set_str(rx, ry, rw, "Press r to load git status.", Style::muted());
                }
            }
        }
    }

    // Bottom status / composer rows.
    let status_y = h - 2;
    let footer_y = h - 1;
    buf.fill_row(0, status_y, w, Style::muted());
    match state.input_mode {
        InputMode::ComposeNote => {
            buf.set_str(1, status_y, w.saturating_sub(2), &format!("Note > {}_", state.input_buf), Style::bold());
        }
        InputMode::NewRun => {
            buf.set_str(1, status_y, w.saturating_sub(2), &format!("New Run > {}_", state.input_buf), Style::bold());
        }
        _ => {
            buf.set_str(1, status_y, w.saturating_sub(2), &state.status_message, Style::muted());
        }
    }
    buf.set_str(
        1,
        footer_y,
        w.saturating_sub(2),
        "j/k:Move  Enter:Open  1-4/Tab:View  a/d:Approve/Deny  n:Note  N:NewRun  p:Project  c:Cancel  r:Refresh  q:Quit",
        Style::muted(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn state_machine_handles_navigation_notes_and_renders_plain_frame() {
        let mut st = AppState::new("http://127.0.0.1:8737".into(), Some("/work/demo".into()));
        st.runs = vec![
            json!({ "id": "run-1", "phase": "building", "active": true, "needs_you": false, "state_reason": "building", "prompt_head": "Add auth" }),
            json!({ "id": "run-2", "phase": "done", "active": false, "needs_you": false, "state_reason": "finished", "prompt_head": "Fix css" }),
        ];
        assert_eq!(st.handle_key(Key::Down), Action::None);
        assert_eq!(st.selected_idx, 1);
        assert_eq!(st.handle_key(Key::Enter), Action::SelectRun("run-2".into()));
        assert_eq!(st.tab, Tab::Transcript);

        assert_eq!(st.handle_key(Key::Char('n')), Action::None);
        assert_eq!(st.input_mode, InputMode::ComposeNote);
        st.handle_key(Key::Char('h'));
        st.handle_key(Key::Char('i'));
        assert_eq!(
            st.handle_key(Key::Enter),
            Action::SendNote { run_id: "run-2".into(), text: "hi".into() }
        );

        let mut buf = Buffer::new(100, 24);
        render_ui(&st, &mut buf);
        let text = buf.to_plain_text();
        assert!(text.contains("TASKMASTER TUI"));
        assert!(text.contains("run-1"));
        assert!(text.contains("run-2"));
    }
}
