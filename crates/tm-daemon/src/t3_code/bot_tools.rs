//! What a bot sees of T3 Code: eight small tools with one meaning each, short answers in plain words,
//! and in every answer the next step. T3 Code's own replies carry some 30 fields per thread; a bot that
//! gets those guesses, so nothing is passed on raw.

use super::*;

/// The longest answer of a thread that is handed over whole.
const ANSWER_CHARS: usize = 8_000;
const LINE_CHARS: usize = 220;

/// A call that changes something in T3 Code. The person allows each one, or AFK Mode does.
pub(crate) enum Act {
    Start,
    Send,
    Answer,
    Stop,
}

/// `t3_code_prompt` is the name from before starting and sending were two tools. Old chats still use it.
pub(crate) fn act(tool: &str, args: &Value) -> Option<Act> {
    Some(match tool {
        "t3_code_start" => Act::Start,
        "t3_code_send" => Act::Send,
        "t3_code_answer" => Act::Answer,
        "t3_code_stop" => Act::Stop,
        "t3_code_prompt" if text(args, "thread_id").is_some() => Act::Send,
        "t3_code_prompt" => Act::Start,
        _ => return None,
    })
}

/// The call may have put work or words into T3 Code.
pub(crate) fn gives_work(tool: &str) -> bool {
    matches!(tool, "t3_code_start" | "t3_code_send" | "t3_code_answer" | "t3_code_prompt")
}

pub(crate) fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The person's own words under a question whether something may go to T3 Code.
pub(crate) fn allows(said: &str) -> bool {
    crate::commit_gate::is_yes(said, "Allow once")
        || matches!(crate::commit_gate::words(said).trim(), "allow" | "allow it" | "queue it" | "yes queue it" | "queue" | "do it" | "yes do it" | "send" | "sure" | "yep" | "yeah")
}

/// Told to every bot that has these tools.
pub(crate) const GUIDE: &str = "\n- T3 Code (a separate app, for when the person names it): only through `t3_code_*`, never by screen, shell or web. New work: `t3_code_start` with its project. More on a thread: `t3_code_threads`, then `t3_code_send`. Another thread: `computer_schedule(action='wait_for', kind='t3_thread')`. What waits is in `queue` of `t3_code_read`: never guess it. Not authorized: the person connects it in Devices -> T3 Code MCP.\n- In both, work you give is watched for you: never poll it. What comes after goes in `then`. Check with `code_read` or `t3_code_read` before you call it done. Nothing is sent or queued unless the tool answered `ok` this turn. Name threads `[title](link)`.";

pub(crate) fn definitions(elsewhere: bool) -> Vec<Value> {
    let thread = json!({ "type": "string", "description": "The thread's id" });
    let mut tools = vec![
        json!({
            "name": "t3_code_status",
            "description": "What T3 Code has right now: whether it is connected, its projects, the threads at work, and the models you can pick. Call it once when you do not know the project or the model.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "t3_code_threads",
            "description": "Find threads, newest first. Each has its id, title, project, state and link.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Words from the title or the conversation" },
                "project": { "type": "string", "description": "Only this project: its name or folder" },
                "state": { "type": "string", "enum": ["working", "needs an answer", "done", "failed", "stopped", "idle"], "description": "Only threads in this state" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 10" }
            } }
        }),
        json!({
            "name": "t3_code_read",
            "description": "Read one thread: its state, what it was last asked, its last answer, what it is doing now, the messages in its queue, and a question it is waiting on.",
            "inputSchema": { "type": "object", "required": ["thread_id"], "properties": {
                "thread_id": thread,
                "show": { "type": "string", "enum": ["answer", "messages", "steps"], "description": "answer (default): the last one in full. messages: the conversation. steps: each command and edit, one line each" },
                "before": { "type": "integer", "description": "With messages or steps: the `older` number of the last reply, to go further back" }
            } }
        }),
        json!({
            "name": "t3_code_start",
            "description": "Start a NEW coding thread. The agent there sees only what you write here, not this chat. For work a thread already has, use `t3_code_send`.",
            "inputSchema": { "type": "object", "required": ["project", "goal"], "properties": {
                "project": { "type": "string", "description": "Where the files are: a project name from `t3_code_status`, or the full path of a folder. A new folder is added as a project" },
                "goal": { "type": "string", "description": "What must be true at the end, and how to check it. Complete: facts, limits and the person's own wishes" },
                "context": { "type": "string", "description": "What is already known or tried" },
                "files": { "type": "array", "items": { "type": "string" }, "description": "Files to look at first" },
                "title": { "type": "string", "description": "A few words" },
                "model": { "type": "string", "description": "Only when the person asked for one, e.g. `opus` or `gemini-4-neon`. Otherwise the last one used in that project" },
                "effort": { "type": "string", "description": "Only when the person asked for one, e.g. `high`" },
                "own_copy": { "type": "boolean", "description": "Work in a separate git worktree. Use it when another thread is at work in the same project" },
                "then": { "type": "string", "description": crate::waits::THEN }
            } }
        }),
        json!({
            "name": "t3_code_send",
            "description": "Say something more to an EXISTING thread. It remembers its own conversation.",
            "inputSchema": { "type": "object", "required": ["thread_id", "message"], "properties": {
                "thread_id": thread,
                "message": { "type": "string" },
                "when": { "type": "string", "enum": ["auto", "queue", "steer", "restart"], "description": "auto (default): now if it can. queue: after its current work. steer: into the work it is doing. restart: drop the current work and do this" },
                "then": { "type": "string", "description": crate::waits::THEN }
            } }
        }),
        json!({
            "name": "t3_code_answer",
            "description": "Answer the question a thread is waiting on. `t3_code_read` shows it with its choices. A permission request can only be answered by the person, in T3 Code.",
            "inputSchema": { "type": "object", "required": ["thread_id"], "properties": {
                "thread_id": thread,
                "answer": { "type": "string", "description": "For one question: a choice's label, or your own words" },
                "answers": { "type": "object", "description": "For several questions: question id to answer; a list where more than one choice is allowed" }
            } }
        }),
        json!({
            "name": "t3_code_stop",
            "description": "Stop the work a thread is doing now. Only one you gave the work to, or one the person told you to stop. Its files stay as they are.",
            "inputSchema": { "type": "object", "required": ["thread_id"], "properties": {
                "thread_id": thread,
                "reason": { "type": "string" }
            } }
        }),
    ];
    // Without linked computers T3 Code has no such tool, and a bot that is offered one tries it.
    if elsewhere {
        for tool in &mut tools {
            tool["inputSchema"]["properties"]["environment_id"] = json!({ "type": "string", "description": "A linked computer; leave out for this one" });
        }
        tools.push(json!({
            "name": "t3_code_environments",
            "description": "The other computers linked to T3 Code.",
            "inputSchema": { "type": "object", "properties": {} }
        }));
    }
    tools
}

pub(crate) fn has_links(cfg: &T3CodeConfig) -> bool {
    cfg.cached_tools.iter().any(|t| t == "t3_environment_links")
}

fn with_env(mut args: Value, env: Option<&str>) -> Value {
    if let Some(env) = env.map(str::trim).filter(|e| !e.is_empty()) {
        args["environmentId"] = json!(env);
    }
    args
}

fn ask(cfg: &T3CodeConfig, tool: &str, args: Value, env: Option<&str>) -> Result<Value> {
    read_tool_with_config(cfg, tool, with_env(args, env)).map(into_mcp_payload)
}

fn cut(said: &str, max: usize) -> String {
    let said = crate::secrets::redact_text(said.trim());
    if said.chars().count() <= max { said } else { format!("{}…", said.chars().take(max).collect::<String>()) }
}

fn one_line(said: &str) -> String {
    cut(&said.split_whitespace().collect::<Vec<_>>().join(" "), LINE_CHARS)
}

/// One word for where a thread stands. A thread that waits for its own helpers is still at work.
pub(crate) fn state(thread: &Value) -> &'static str {
    let raw = thread["status"].as_str().unwrap_or("idle").to_ascii_lowercase();
    let busy = thread["blockedOnThreadWait"] == true || thread["pendingBackgroundTasks"].as_array().is_some_and(|t| !t.is_empty());
    match raw.as_str() {
        _ if thread["pendingRequestCount"].as_u64().is_some_and(|n| n > 0) => "needs an answer",
        "completed" | "idle" | "waiting" if busy => "working",
        "idle" => "idle",
        other => match plain_thread_status(other) {
            "running" => "working",
            "needs input" => "needs an answer",
            known => known,
        },
    }
}

fn ago(thread: &Value, now: u64) -> Option<String> {
    let at = crate::time::parse_rfc3339(thread["updatedAt"].as_str()?)?;
    Some(match now.saturating_sub(at) {
        s if s < 60 => "just now".into(),
        s if s < 3_600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3_600),
        s => format!("{} days ago", s / 86_400),
    })
}

fn card(thread: &Value, projects: &[T3Project], now: u64) -> Option<Value> {
    let mut out = json!({
        "thread_id": thread["threadId"].as_str().or(thread["id"].as_str())?,
        "title": one_line(thread["title"].as_str().unwrap_or("Untitled thread")),
        "state": state(thread),
    });
    let project = thread["projectId"].as_str().and_then(|id| projects.iter().find(|p| p.id == id));
    let more = [
        ("project", project.map(|p| p.name.clone())),
        ("model", thread["model"].as_str().map(str::to_string)),
        ("last_change", ago(thread, now)),
        ("link", thread["link"].as_str().and_then(crate::waits::link_target)),
    ];
    for (key, value) in more {
        if let Some(value) = value {
            out[key] = json!(value);
        }
    }
    Some(out)
}

/// A helper that another thread started for itself. Nobody writes to those.
fn is_helper(thread: &Value) -> bool {
    thread["relationshipToParent"] == "subagent"
}

fn models(cfg: &T3CodeConfig) -> Vec<Value> {
    let Ok(all) = ask(cfg, "orchestrator_capabilities", json!({}), None) else { return Vec::new() };
    let usable = |p: &&Value| p["constraints"].as_array().is_none_or(Vec::is_empty) && p["models"].as_array().is_some_and(|m| !m.is_empty());
    all["providers"].as_array().into_iter().flatten().filter(usable).map(|p| {
        let ids: Vec<&str> = p["models"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str()).take(6).collect();
        json!({ "engine": p["displayName"].as_str().or(p["providerInstanceId"].as_str()), "models": ids })
    }).collect()
}

pub(crate) fn overview(cfg: &T3CodeConfig) -> Result<Value> {
    let projects = t3_projects(cfg, None)?;
    let list = ask(cfg, "t3_thread_list", json!({ "allProjects": true, "limit": 50 }), None)?;
    let now = unix_now_secs();
    let threads: Vec<&Value> = list["threads"].as_array().into_iter().flatten().filter(|t| !is_helper(t)).collect();
    let going: Vec<Value> = threads.iter().filter(|t| matches!(state(t), "working" | "needs an answer")).filter_map(|t| card(t, &projects, now)).take(10).collect();
    Ok(json!({
        "connected": true,
        "projects": projects.iter().take(40).map(|p| json!({ "name": p.name, "folder": p.path })).collect::<Vec<_>>(),
        "at_work": going,
        "models": models(cfg),
        "next": "Start work with `t3_code_start` and one of these projects. Leave `model` out unless the person asked for one.",
    }))
}

pub(crate) fn find(cfg: &T3CodeConfig, args: &Value) -> Result<Value> {
    let env = text(args, "environment_id");
    let env = env.as_deref();
    let projects = t3_projects(cfg, env)?;
    let wanted = text(args, "state");
    let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize;
    // Helpers and other states are dropped here, so more are asked for than shown.
    let mut query = json!({ "limit": if wanted.is_some() { 100 } else { (limit * 3).min(100) } });
    let project = text(args, "project").or_else(|| text(args, "project_path"));
    match project {
        Some(named) => query["projectId"] = json!(pick_project(&projects, &named)?.id),
        None => query["allProjects"] = json!(true),
    }
    let now = unix_now_secs();
    let mut found: Vec<Value> = match text(args, "query") {
        Some(words) => {
            query["query"] = json!(words);
            query.as_object_mut().map(|q| q.remove("allProjects"));
            let hits = ask(cfg, "t3_thread_search", query, env)?;
            let hits = hits["matches"].as_array().or(hits["threads"].as_array()).cloned().unwrap_or_default();
            // A match says where the words are, not how the thread stands.
            let all = ask(cfg, "t3_thread_list", json!({ "allProjects": true, "limit": 100 }), env)?;
            let known = all["threads"].as_array().cloned().unwrap_or_default();
            let mut seen = std::collections::HashSet::new();
            hits.iter().filter(|h| h["threadId"].as_str().is_some_and(|id| seen.insert(id.to_string()))).filter_map(|h| {
                let whole = known.iter().find(|t| t["threadId"] == h["threadId"]);
                if whole.is_some_and(is_helper) {
                    return None;
                }
                let mut out = card(whole.unwrap_or(h), &projects, now)?;
                if whole.is_none() {
                    out["state"] = json!("unknown, read it");
                }
                if let Some(snippet) = h["snippet"].as_str() {
                    out["found"] = json!(one_line(snippet));
                }
                Some(out)
            }).collect()
        }
        None => {
            let list = ask(cfg, "t3_thread_list", query, env)?;
            let list = list["threads"].as_array().context("T3 Code returned an unrecognized thread list.")?.clone();
            list.iter().filter(|t| !is_helper(t)).filter_map(|t| card(t, &projects, now)).collect()
        }
    };
    if let Some(wanted) = wanted {
        found.retain(|t| t["state"] == wanted.as_str());
    }
    found.truncate(limit);
    let next = if found.is_empty() { "Nothing found. Try other words, or leave out the project and state." } else { "Read one with `t3_code_read`, or go on in it with `t3_code_send`." };
    Ok(json!({ "threads": found, "next": next }))
}

fn last_words(items: &[Value], kind: &str) -> Option<String> {
    items.iter().rev().filter(|i| i["type"] == kind).filter_map(|i| i["text"].as_str()).map(str::trim).find(|t| !t.is_empty()).map(str::to_string)
}

/// The questions a thread waits on, each with its id and choices.
fn open_question(cfg: &T3CodeConfig, thread_id: &str, env: Option<&str>) -> Result<Option<Value>> {
    let list = ask(cfg, "t3_pending_request", json!({ "action": "list", "threadId": thread_id }), env)?;
    let Some(id) = list["requestIds"].as_array().and_then(|ids| ids.first()).and_then(Value::as_str) else { return Ok(None) };
    ask(cfg, "t3_pending_request", json!({ "action": "read", "threadId": thread_id, "requestId": id }), env).map(Some)
}

fn plain_questions(request: &Value) -> Vec<Value> {
    request["questions"].as_array().into_iter().flatten().map(|q| json!({
        "id": q["id"],
        "question": cut(q["question"].as_str().unwrap_or_default(), 1_000),
        "choices": q["options"].as_array().into_iter().flatten().map(|o| json!({ "label": o["label"], "means": one_line(o["description"].as_str().unwrap_or_default()) })).collect::<Vec<_>>(),
        "several_allowed": q["multiSelect"] == true,
        "own_words_allowed": q["allowCustomAnswer"] != false,
    })).collect()
}

/// The messages that wait in a thread, in the order they will run. `None` when T3 Code can't tell.
fn queue(cfg: &T3CodeConfig, thread_id: &str, env: Option<&str>) -> Option<Vec<String>> {
    if !cfg.cached_tools.iter().any(|t| t == "t3_queue" || t == "tool_call") {
        return None;
    }
    let list = ask(cfg, "t3_queue", json!({ "action": "list", "threadId": thread_id }), env).ok()?;
    Some(list["items"].as_array()?.iter().filter_map(|i| i["text"].as_str()).map(str::to_string).collect())
}

/// The start of a message, to know it again. T3 Code shortens what it lists.
fn same_words(a: &str, b: &str) -> bool {
    let start = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect::<String>();
    !a.trim().is_empty() && start(a) == start(b)
}

/// The message is in the thread: in its queue, or among the last things it was asked.
pub(crate) fn has_message(cfg: &T3CodeConfig, thread_id: &str, env: Option<&str>, message: &str) -> bool {
    if queue(cfg, thread_id, env).is_some_and(|q| q.iter().any(|m| same_words(m, message))) {
        return true;
    }
    ask(cfg, "t3_thread_read", json!({ "threadId": thread_id, "view": "messages", "limit": 10, "runLimit": 1, "maxCharsPerItem": 1_000 }), env)
        .is_ok_and(|got| got["items"].as_array().into_iter().flatten().any(|i| i["type"] == "user_message" && i["text"].as_str().is_some_and(|t| same_words(t, message))))
}

pub(crate) fn read(cfg: &T3CodeConfig, args: &Value) -> Result<Value> {
    let id = text(args, "thread_id").context("`thread_id` is required. Find it with `t3_code_threads`.")?;
    let env = text(args, "environment_id");
    let env = env.as_deref();
    let show = text(args, "show").unwrap_or_else(|| "answer".into());
    let (view, limit, chars) = match show.as_str() {
        "messages" => ("messages", 10, 1_500),
        "steps" => ("activity", 25, LINE_CHARS),
        _ => ("messages", 10, ANSWER_CHARS),
    };
    let mut query = json!({ "threadId": id, "view": view, "limit": limit, "runLimit": 1, "maxCharsPerItem": chars });
    if show != "answer" && let Some(before) = args["before"].as_u64() {
        query["beforePosition"] = json!(before);
    }
    let got = ask(cfg, "t3_thread_read", query, env)?;
    let thread = if got["thread"].is_object() { &got["thread"] } else { &got };
    let items = got["items"].as_array().cloned().unwrap_or_default();
    let mut out = card(thread, &[], unix_now_secs()).unwrap_or_else(|| json!({ "thread_id": id, "state": state(thread) }));
    if let Some(branch) = thread["branch"].as_str() {
        out["branch"] = json!(branch);
    }
    if let Some(folder) = thread["worktreePath"].as_str() {
        out["folder"] = json!(folder);
    }
    let stands = state(thread);
    if let Some(waiting) = queue(cfg, &id, env) {
        // Said even when it is empty, so nobody has to guess what is in it.
        out["queue"] = if waiting.is_empty() { json!("empty") } else { json!(waiting.iter().map(|m| cut(m, 500)).collect::<Vec<_>>()) };
    }
    if show == "answer" {
        if let Some(said) = last_words(&items, "user_message") {
            out["last_asked"] = json!(cut(&said, 400));
        }
        if let Some(said) = last_words(&items, "assistant_message") {
            out[if stands == "working" { "last_said" } else { "answer" }] = json!(cut(&said, ANSWER_CHARS));
        }
        if stands == "working"
            && let Ok(now) = ask(cfg, "t3_thread_read", json!({ "threadId": id, "view": "activity", "limit": 4, "runLimit": 1, "maxCharsPerItem": LINE_CHARS }), env)
        {
            out["doing"] = json!(now["items"].as_array().into_iter().flatten().filter_map(step_line).collect::<Vec<_>>());
        }
    } else {
        out[show.as_str()] = json!(items.iter().filter_map(|i| if show == "steps" { step_line(i) } else {
            let who = if i["type"] == "user_message" { "asked" } else { "thread" };
            Some(json!(format!("{who}: {}", cut(i["text"].as_str()?, 1_500))))
        }).collect::<Vec<_>>());
        if let Some(older) = got["earlierPosition"].as_u64() {
            out["older"] = json!(older);
        }
    }
    out["next"] = json!(match stands {
        "needs an answer" => match open_question(cfg, &id, env) {
            Ok(Some(request)) => {
                out["questions"] = json!(plain_questions(&request));
                "It waits for these answers. Give them with `t3_code_answer` when you know them from the person or the task; otherwise ask the person."
            }
            _ => "It waits for a permission that only the person can give, in T3 Code. Send them the link.",
        },
        "working" => "Still at work. Do not read it again and again. If you gave it this work, its result comes to you. If not, `computer_schedule(action='wait_for', kind='t3_thread')` tells you when it ends.",
        "done" | "idle" => "Its turn is over. Check the answer against what was asked. Send what is missing with `t3_code_send`.",
        "failed" => "It broke off. Read `show: steps` for the reason, then go on in the same thread with `t3_code_send`.",
        _ => "It was stopped. It goes on only if someone sends it a message.",
    });
    Ok(out)
}

fn step_line(item: &Value) -> Option<Value> {
    let kind = item["type"].as_str()?.replace('_', " ");
    let words = item["text"].as_str().filter(|t| !t.trim().is_empty()).or(item["title"].as_str())?;
    let bad = if item["status"] == "failed" { " (failed)" } else { "" };
    Some(json!(format!("{kind}{bad}: {}", one_line(words))))
}

/// A thread was given work: what the bot needs to go on, and nothing of the text it just wrote.
fn given(out: T3PromptResult, new: bool, place: Option<usize>) -> Value {
    json!({
        "ok": true,
        "thread_id": out.thread_id,
        "link": out.link,
        "state": match place {
            Some(place) => format!("in the queue, number {place}. It runs when the work before it is done"),
            None => "working".into(),
        },
        "note": out.note,
        "next": format!("{} It is watched for you. Do not poll it: do other work, or end your turn and tell the person what runs. You are woken when it is done only if you gave `then`; otherwise the person gets the result.", if new { "Started." } else { "Delivered." }),
    })
}

pub(crate) fn give(req: &T3PromptRequest, default_project: &Path) -> Result<Value> {
    let new = req.thread_id.as_deref().is_none_or(|t| t.trim().is_empty());
    let out = dispatch_prompt(req, Some(default_project))?;
    let place = (!new).then(|| {
        let waiting = queue(&load_config(), out.thread_id.as_deref()?, req.environment_id.as_deref())?;
        waiting.iter().rposition(|m| same_words(m, &out.crafted_prompt)).map(|at| at + 1)
    }).flatten();
    Ok(given(out, new, place))
}

/// The bot's words for each open question. A choice may be named by its label in any case.
fn fit_answers(request: &Value, args: &Value) -> Result<Value> {
    let questions = request["questions"].as_array().cloned().unwrap_or_default();
    let named = args["answers"].as_object();
    let single = text(args, "answer");
    if questions.len() > 1 && named.is_none() {
        bail!("There are {} questions. Give `answers` with each question's id: {}", questions.len(), json!(plain_questions(request)));
    }
    let mut out = serde_json::Map::new();
    for q in &questions {
        let id = q["id"].as_str().context("T3 Code sent a question without an id.")?;
        let given = named.and_then(|n| n.get(id).or_else(|| (questions.len() == 1).then(|| n.values().next()).flatten())).cloned().or_else(|| single.clone().map(Value::String));
        let Some(given) = given else {
            if q["required"] == false { continue }
            bail!("No answer for `{id}`: {}", json!(plain_questions(request)));
        };
        let fit = |said: &str| -> Result<Value> {
            let choice = q["options"].as_array().into_iter().flatten().find(|o| ["label", "value"].iter().any(|k| o[*k].as_str().is_some_and(|l| l.trim().eq_ignore_ascii_case(said.trim()))));
            match choice {
                Some(o) => Ok(o.get("value").filter(|v| v.is_string()).unwrap_or(&o["label"]).clone()),
                None if q["allowCustomAnswer"] != false => Ok(json!(said)),
                None => bail!("`{said}` is not one of the choices: {}", json!(plain_questions(request))),
            }
        };
        let many = q["multiSelect"] == true;
        let fitted = match &given {
            Value::Array(all) if many => Value::Array(all.iter().filter_map(Value::as_str).map(fit).collect::<Result<_>>()?),
            Value::String(said) if many => json!([fit(said)?]),
            Value::String(said) => fit(said)?,
            _ => bail!("Answer `{id}` with text{}.", if many { " or a list of texts" } else { "" }),
        };
        out.insert(id.to_string(), fitted);
    }
    Ok(Value::Object(out))
}

pub(crate) fn answer(cfg: &T3CodeConfig, args: &Value) -> Result<Value> {
    let id = text(args, "thread_id").context("`thread_id` is required.")?;
    let env = text(args, "environment_id");
    let env = env.as_deref();
    let request = open_question(cfg, &id, env)?
        .context("This thread has no open question. If it still waits, it wants a permission that only the person can give in T3 Code.")?;
    let answers = fit_answers(&request, args)?;
    let sent = with_env(json!({ "action": "respond", "threadId": id, "requestId": request["requestId"], "answers": answers }), env);
    dispatch_once_with_timeout(cfg, "t3_pending_request", sent, SEND_TIMEOUT)?;
    Ok(json!({ "ok": true, "thread_id": id, "answered": answers, "state": "working", "next": "Answered. The thread goes on, and its result comes to you. Do not poll it." }))
}

pub(crate) fn stop(cfg: &T3CodeConfig, args: &Value) -> Result<Value> {
    let id = text(args, "thread_id").context("`thread_id` is required.")?;
    let mut call = json!({ "threadId": id });
    if let Some(reason) = text(args, "reason") {
        call["reason"] = json!(reason.chars().take(500).collect::<String>());
    }
    dispatch_once_with_timeout(cfg, "t3_thread_interrupt", with_env(call, text(args, "environment_id").as_deref()), SEND_TIMEOUT)?;
    Ok(json!({ "ok": true, "thread_id": id, "state": "stopped", "next": "Stopped. What it changed so far is still there. It goes on when it gets a message." }))
}

/// Why a call failed, with the way out where there is one.
pub(crate) fn explain(err: &anyhow::Error) -> String {
    if is_gone(err) {
        return "That thread is not in T3 Code any more, or never was. Find the right one with `t3_code_threads`.".into();
    }
    format!("{err:#}")
}

/// Built-in MCP toolset giving Taskmaster's bots T3 Code.
pub struct T3CodeTools {
    default_project: PathBuf,
}

impl T3CodeTools {
    pub fn new(default_project: PathBuf) -> Self {
        Self { default_project }
    }
}

#[async_trait::async_trait]
impl Extension for T3CodeTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if grant.page != "main" { Vec::new() } else { definitions(has_links(&load_config())) }
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let tool = tm_dictionary::strip_dict_prefix(name).to_string();
        if grant.page != "main" || !tool.starts_with("t3_code_") {
            return None;
        }
        let (project, args) = (self.default_project.clone(), args.clone());
        let done = tokio::task::spawn_blocking(move || {
            Some(match (tool.as_str(), act(&tool, &args)) {
                (_, Some(Act::Start | Act::Send)) => serde_json::from_value::<T3PromptRequest>(args)
                    .with_context(|| format!("invalid arguments for {tool}"))
                    .and_then(|req| give(&req, &project)),
                (_, Some(Act::Answer)) => answer(&load_config(), &args),
                (_, Some(Act::Stop)) => stop(&load_config(), &args),
                ("t3_code_status", _) => sync_mcp_capabilities().and_then(|cfg| overview(&cfg)),
                ("t3_code_threads", _) => find(&load_config(), &args),
                ("t3_code_read", _) => read(&load_config(), &args),
                ("t3_code_environments", _) => list_environments().map(into_mcp_payload),
                _ => return None,
            })
        })
        .await
        .unwrap_or_else(|e| Some(Err(anyhow::anyhow!("{e}"))))?;
        Some(match done {
            Ok(val) => json!({ "content": [{ "type": "text", "text": val.to_string() }] }),
            Err(err) => json!({ "isError": true, "content": [{ "type": "text", "text": explain(&err) }] }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;

    /// A T3 Code that answers from `reply` and notes what it was asked.
    async fn stand_in(reply: fn(&str, &Value) -> Result<Value, &'static str>) -> (T3CodeConfig, Calls) {
        use axum::{Json, Router, routing::post};
        let calls: Calls = Arc::default();
        let seen = Arc::clone(&calls);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |Json(body): Json<Value>| {
            let seen = Arc::clone(&seen);
            async move {
                let (name, args) = (body["params"]["name"].as_str().unwrap_or("").to_string(), body["params"]["arguments"].clone());
                let result = if name.is_empty() { json!({ "protocolVersion": "2025-06-18" }) } else {
                    let out = reply(&name, &args);
                    seen.lock().unwrap().push((name, args));
                    match out {
                        Ok(v) => json!({ "content": [{ "type": "text", "text": v.to_string() }] }),
                        Err(code) => json!({ "isError": true, "content": [{ "type": "text", "text": json!({ "code": code, "message": "No." }).to_string() }] }),
                    }
                };
                Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result }))
            }
        }));
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cached_tools = ["t3_thread_launch", "t3_thread_send", "t3_thread_interrupt", "t3_pending_request"].map(String::from).to_vec();
        (T3CodeConfig { endpoint, cached_tools, ..Default::default() }, calls)
    }

    async fn run<T: Send + 'static>(cfg: &T3CodeConfig, f: impl FnOnce(&T3CodeConfig) -> T + Send + 'static) -> T {
        let cfg = cfg.clone();
        tokio::task::spawn_blocking(move || f(&cfg)).await.unwrap()
    }

    fn world(name: &str, args: &Value) -> Result<Value, &'static str> {
        let thread = |id: &str, status: &str, more: Value| {
            let mut t = json!({ "threadId": id, "projectId": "p-1", "title": format!("Thread {id}"), "status": status, "model": "opus", "itemCount": 9, "updatedAt": "2026-12-28T06:00:00Z" });
            for (k, v) in more.as_object().unwrap() {
                t[k] = v.clone();
            }
            t
        };
        Ok(match name {
            "t3_project_list" => json!({ "projects": [{ "id": "p-1", "title": "Game", "workspaceRoot": "/work/game" }] }),
            "t3_thread_list" => json!({ "threads": [
                thread("busy", "running", json!({})), thread("helper", "running", json!({ "relationshipToParent": "subagent" })),
                thread("watching", "waiting", json!({ "blockedOnThreadWait": true })), thread("asks", "waiting", json!({})), thread("over", "completed", json!({})),
            ] }),
            "t3_thread_search" => json!({ "matches": [{ "threadId": "over", "title": "Thread over", "snippet": "the  boss\nfight" }, { "threadId": "over" }, { "threadId": "helper" }] }),
            "orchestrator_capabilities" => json!({ "providers": [
                { "providerInstanceId": "off", "displayName": "Off", "models": [{ "id": "claude-opus-1" }], "constraints": ["Not signed in."] },
                { "providerInstanceId": "claudeAgent", "displayName": "Claude", "constraints": [], "models": [
                    { "id": "claude-opus-5-6", "label": "Claude Opus 5.6", "options": [{ "id": "effort", "values": ["low", "high"] }] }] },
                { "providerInstanceId": "codex", "displayName": "Codex", "constraints": [], "models": [
                    { "id": "gpt-6.2-sol", "options": [{ "id": "reasoningEffort", "values": ["low", "ultra"] }] }] },
            ] }),
            "t3_thread_read" if args["threadId"] == "gone" => return Err("thread_not_found"),
            "t3_thread_read" if args["view"] == "activity" => json!({ "thread": thread("busy", "running", json!({})), "earlierPosition": 4, "items": [
                { "type": "command_execution", "status": "failed", "text": "$ cargo   test\nerror" }] }),
            "t3_thread_read" => json!({ "thread": thread("asks", "waiting", json!({ "pendingRequestCount": 1 })), "items": [
                { "type": "user_message", "text": "Make the boss" }, { "type": "assistant_message", "text": "Which colour?" }] }),
            "t3_pending_request" if args["action"] == "list" => json!({ "requestIds": ["r-1"] }),
            "t3_pending_request" if args["action"] == "read" => json!({ "requestId": "r-1", "questions": [{ "id": "q-1", "header": "Colour", "question": "Which colour?",
                "options": [{ "label": "Red", "description": "Hot" }, { "label": "Blue", "description": "Cold", "value": "blue-1" }], "allowCustomAnswer": false }] }),
            "t3_pending_request" | "t3_thread_interrupt" => json!({ "ok": true }),
            "t3_thread_send" | "t3_thread_launch" => json!({ "threadId": "th-1", "link": "https://app.t3.codes/threads/th-1" }),
            other => panic!("{other}"),
        })
    }

    #[tokio::test]
    async fn a_bot_sees_projects_states_and_questions_in_plain_words() {
        let (cfg, calls) = stand_in(world).await;
        let all = run(&cfg, overview).await.unwrap();
        assert_eq!(all["projects"][0], json!({ "name": "Game", "folder": "/work/game" }));
        let at_work: Vec<_> = all["at_work"].as_array().unwrap().iter().map(|t| (t["thread_id"].as_str().unwrap(), t["state"].as_str().unwrap())).collect();
        assert_eq!(at_work, [("busy", "working"), ("watching", "working"), ("asks", "needs an answer")], "no helpers, and waiting for a helper is work");
        assert_eq!(all["models"].as_array().unwrap().len(), 2, "an engine that is signed out is not offered");

        let found = run(&cfg, |c| find(c, &json!({ "query": "boss" }))).await.unwrap();
        assert_eq!(found["threads"].as_array().unwrap().len(), 1);
        assert_eq!((&found["threads"][0]["state"], &found["threads"][0]["project"], &found["threads"][0]["found"]), (&json!("done"), &json!("Game"), &json!("the boss fight")));
        let found = run(&cfg, |c| find(c, &json!({ "project": "/work/game", "state": "done" }))).await.unwrap();
        assert_eq!(found["threads"].as_array().unwrap().len(), 1);

        let asks = run(&cfg, |c| read(c, &json!({ "thread_id": "asks" }))).await.unwrap();
        assert_eq!((&asks["state"], &asks["answer"], &asks["last_asked"]), (&json!("needs an answer"), &json!("Which colour?"), &json!("Make the boss")));
        assert_eq!(asks["questions"][0]["choices"][1]["label"], "Blue");
        assert!(asks["next"].as_str().unwrap().contains("t3_code_answer"));
        let steps = run(&cfg, |c| read(c, &json!({ "thread_id": "busy", "show": "steps" }))).await.unwrap();
        assert_eq!((&steps["steps"][0], &steps["older"]), (&json!("command execution (failed): $ cargo test error"), &json!(4)));

        assert!(run(&cfg, |c| answer(c, &json!({ "thread_id": "asks", "answer": "green" }))).await.unwrap_err().to_string().contains("not one of the choices"));
        run(&cfg, |c| answer(c, &json!({ "thread_id": "asks", "answer": "blue" }))).await.unwrap();
        assert_eq!(calls.lock().unwrap().last().unwrap().1, json!({ "action": "respond", "threadId": "asks", "requestId": "r-1", "answers": { "q-1": "blue-1" } }));
        run(&cfg, |c| stop(c, &json!({ "thread_id": "busy" }))).await.unwrap();
        assert_eq!(calls.lock().unwrap().last().unwrap().0, "t3_thread_interrupt");
    }

    #[tokio::test]
    async fn a_thread_that_was_deleted_ends_the_wait_for_it() {
        let (cfg, _) = stand_in(world).await;
        let err = run(&cfg, |c| read(c, &json!({ "thread_id": "gone" }))).await.unwrap_err();
        assert!(explain(&err).contains("t3_code_threads"));
        assert!(matches!(run(&cfg, |c| probe_thread_with_config(c, "gone", None)).await, crate::waits::ProbeResult::Failed { .. }));
    }

    #[tokio::test]
    async fn a_new_thread_gets_the_model_meant_and_an_old_one_only_the_new_words() {
        let (cfg, calls) = stand_in(world).await;
        let go = |req: Value| {
            let req: T3PromptRequest = serde_json::from_value(req).unwrap();
            run(&cfg, move |c| dispatch_prompt_with_config(c, &req, Some(Path::new("/work/taskmaster")), Duration::from_secs(5), 1, Duration::ZERO))
        };
        let last = || calls.lock().unwrap().last().unwrap().1.clone();
        go(json!({ "project": "Game", "goal": "Go", "model": "opus 5.6", "effort": "High", "own_copy": true })).await.unwrap();
        assert_eq!(last()["modelSelection"], json!({ "instanceId": "claudeAgent", "model": "claude-opus-5-6", "options": { "effort": "high" } }));
        assert_eq!(last()["workspaceStrategy"]["type"], "worktree");
        go(json!({ "project": "Game", "goal": "Go", "model": "codex", "effort": "ultra" })).await.unwrap();
        assert_eq!(last()["modelSelection"]["options"], json!({ "reasoningEffort": "ultra" }));
        assert!(go(json!({ "project": "Game", "goal": "Go", "model": "llama" })).await.unwrap_err().to_string().contains("claude-opus-5-6"));
        assert!(go(json!({ "project": "Game", "goal": "Go", "model": "codex", "effort": "max" })).await.unwrap_err().to_string().contains("low, ultra"));

        let out = go(json!({ "thread_id": "over", "message": "Now the sound", "when": "queue" })).await.unwrap();
        assert_eq!((&last()["message"], &last()["mode"]), (&json!("Now the sound"), &json!("queue")), "no folder of ours in a thread that has its own");
        let told = given(out, false, None).to_string();
        assert!(told.contains("Delivered.") && !told.contains("Now the sound"));
    }

    #[tokio::test]
    async fn the_queue_is_read_and_a_lost_answer_is_looked_up_before_a_second_try() {
        fn t3(name: &str, args: &Value) -> Result<Value, &'static str> {
            match name {
                "t3_queue" => Ok(json!({ "items": [{ "queuedRunId": "r-65", "text": "Fix  the footer", "truncated": false }], "nextCursor": null })),
                // It took the message, and its answer was unreadable.
                "t3_thread_send" => Ok(json!({ "ok": false })),
                "t3_thread_read" if args["threadId"] == "env-1" => Err("invalid_request"),
                _ => world(name, args),
            }
        }
        let (mut cfg, _) = stand_in(t3).await;
        cfg.cached_tools.push("t3_queue".into());
        let got = run(&cfg, |c| read(c, &json!({ "thread_id": "asks" }))).await.unwrap();
        assert_eq!(got["queue"], json!(["Fix  the footer"]), "what waits is said in its own words");
        assert!(run(&cfg, |c| has_message(c, "asks", None, "Fix the footer")).await);
        assert!(run(&cfg, |c| has_message(c, "asks", None, "Make the boss")).await, "it already runs");
        assert!(!run(&cfg, |c| has_message(c, "asks", None, "Something else")).await);

        // The id of the computer is not a thread, and a wait on it would never end.
        let err = run(&cfg, |c| thread_to_watch_with_config(c, Some("env-1"), None, None)).await.unwrap_err().to_string();
        assert!(err.contains("nothing is watched") && err.contains("`busy`"), "{err}");
        let hit = run(&cfg, |c| thread_to_watch_with_config(c, Some("env-1"), Some("thread over"), None)).await.unwrap();
        assert_eq!((hit.0.as_str(), hit.1.as_str()), ("over", "Thread over"));
        assert!(matches!(run(&cfg, |c| probe_thread_with_config(c, "env-1", None)).await, crate::waits::ProbeResult::Failed { .. }));
    }

    #[test]
    fn a_typed_yes_is_a_yes_and_other_words_are_not() {
        assert!(["Allow once", "Queue it", "yes, queue it", "ok"].iter().all(|s| allows(s)));
        assert!(["Deny", "queue it after the footer", "no", ""].iter().all(|s| !allows(s)));
    }

    #[test]
    fn only_tools_that_can_work_are_offered() {
        let names = |links| definitions(links).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert!(!names(false).contains(&"t3_code_environments".to_string()) && names(true).contains(&"t3_code_environments".to_string()));
        assert!(definitions(false).iter().all(|t| t["inputSchema"]["properties"].get("environment_id").is_none()));
        for name in names(true) {
            let works = !crate::afk::is_work(&name);
            assert_eq!(works, act(&name, &json!({})).is_none(), "{name}: AFK Mode and the approval card agree on what is work");
        }
    }

    /// Reads the real T3 Code of this computer and changes nothing. `TM_T3_CONFIG=<t3-code.json> cargo test -- --ignored --nocapture real_t3`
    #[test]
    #[ignore = "needs a running T3 Code"]
    fn real_t3_answers_short_and_quick() {
        let file = std::env::var("TM_T3_CONFIG").unwrap();
        let cfg: T3CodeConfig = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let time = |what: &str, f: &dyn Fn() -> Result<Value>| {
            let mut took: Vec<f64> = Vec::new();
            let mut out = json!(null);
            for _ in 0..20 {
                let began = std::time::Instant::now();
                out = f().unwrap();
                took.push(began.elapsed().as_secs_f64() * 1e3);
            }
            took.sort_by(f64::total_cmp);
            println!("{what}: median {:.1} ms, slowest {:.1} ms, {} characters", took[10], took[19], out.to_string().len());
            out
        };
        time("status", &|| overview(&cfg));
        let list = time("threads", &|| find(&cfg, &json!({})));
        time("search", &|| find(&cfg, &json!({ "query": "phone" })));
        let id = list["threads"][0]["thread_id"].as_str().unwrap().to_string();
        for show in ["answer", "messages", "steps"] {
            time(show, &|| read(&cfg, &json!({ "thread_id": id, "show": show })));
        }
        time("one look of a wait", &|| Ok(json!(matches!(probe_thread_with_config(&cfg, &id, None), crate::waits::ProbeResult::Running { .. }))));
        time("before: whole thread", &|| ask(&cfg, "t3_thread_read", json!({ "threadId": id }), None));
        time("before: thread list", &|| ask(&cfg, "t3_thread_list", json!({ "allProjects": true, "limit": 10 }), None));
        println!("{}", serde_json::to_string_pretty(&read(&cfg, &json!({ "thread_id": id })).unwrap()).unwrap().chars().take(1500).collect::<String>());
        println!("{}", overview(&cfg).unwrap().to_string().chars().take(1800).collect::<String>());
    }
}
