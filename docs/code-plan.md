# Code: from prototype to a daily tool

Goal: a person works on real, valuable repositories in **Code** all day and does not need another coding app.
The reference is T3 Code, read from its public source (MIT) on 31 December 2026.

## Rules for every stage

- The small things count as much as the features. They are listed in `code-details.md`, and a stage is not done while one of its boxes is open.
- Nothing is called done from its code alone. Each item has a test that fails without it, and each stage ends with real engines on a real repository.
- Screens live in `web/src/next/code`, use the tokens, and are checked in both themes, narrow and wide, with 60 threads and a 6,000 entry thread.
- Reuse before writing: much of what is missing exists for Runs (table at the end).
- Hot paths name their `frequency × cardinality`.

## Stage 1. It never loses work

Found by review. Items marked * were confirmed again by hand; the rest are proven by their failing test first.

1. *Going back after a branch switch or rebase writes the old branch over the new one. Refuse when `HEAD` is no longer where the message ran, and say why.
2. *Two threads in one checkout, or a person editing during a turn: their files count as the thread's. One turn at a time per checkout, attribution from what the agent's tools touched, and a warning for the rest.
3. *Going back breaks symlinks, submodules, file modes, LFS and CRLF. Let git write the files from a temporary index.
4. A crash in the middle of a turn leaves changes that cannot be seen or taken back. Save the state on the next start and close open steps.
5. Commit: a failing hook must leave the index as it was, a merge must not take in unrelated files, no commit in the middle of a rebase.
6. Every git command is non-interactive and has a limit, and shows git's own words when it fails. No false "does not merge cleanly".
7. A message sent as a turn ends can wait forever. One lock for the queue and the driver.
8. An engine that is signed out says so: keep the end of its error output. A turn that sleeps through a closed lid recovers or says so.
9. A checkpoint reads the whole repository twice a turn. Start from the existing index, and leave out very large untracked files with a note.
10. *An agent may read every thread's files under `~/.taskmaster/code`. Only its own attachments.
11. A device without admin rights cannot add a folder. "Yes to all" does not open the local network.
12. A project in a subfolder of a repository works like any other.
13. Closed terminals free their place. Logs are compacted and left in memory only while shown. Search and `@` do not read everything per key.
14. An answer that talks about a "rate limit" is not a limit.

**Done when** a drill script (kill the daemon mid-turn and mid-restore, switch branch, edit during a turn, failing hook, signed-out engine, 50,000 file repository) passes with no lost byte.

## Stage 2. A live line to each engine

Today Claude Code and Codex are started once per message and cannot ask anything. That one fact blocks most of what makes T3 Code feel good. Keep a live session with each engine (Claude's two-way stream, Codex's app server, ACP for the others) and translate it into the same events.

- Approvals that work with every engine: once, for this thread, always in this project, or no with a reason.
- Administrator commands and secrets, for bots and Code: a card with the exact command and a password field. The password goes straight to `sudo`; no agent ever holds it.
- Questions with choices, answered in the thread and from the phone.
- Steering: a message reaches the agent while it works, without ending the turn.
- The agent's own to-do list and its subagents, shown live.
- **Delegated tasks**: an agent hands a piece of work to another agent on any engine, on a branch of its own if wanted, goes on, and is woken when it is done. The person sees each helper, can open it, write to it and stop it.
- How full the context is, and Compact.
- Limits before they are hit, Resume at reset, sign-in state and versions.
- Rewind and fork of the conversation, not only of the files.
- The engine's own commands and skills behind `/` and `$`.
- Models, effort and other options read from the engine instead of a fixed list.

Each engine offers what it can; the screen shows only that. The way of today stays as the fallback until the new one passes the same tests.

## In a real setup

An agent has to work where the person works, not in a tidy test project. What holds:

- Its commands run in a sandbox that hides the home folder. They have the person's git settings and registry without the keys, the usual toolchains, and one cache for npm, Yarn, Bun, pip, uv, Go, Gradle, Maven, Deno, pre-commit and Composer that lasts (`code_threads/setup.rs`).
- What needs a key goes through `run_as_me`: the exact command on a card, answered in the person's own app, written down in `admin.log`. "Always here" keeps that one command for that project. A command with a warning asks each time.
- The person's own MCP servers and the project's `.mcp.json` are there for Claude, Codex has those of its `config.toml`, and the others are given the project's local ones. Each tool asks, in every mode but full access.
- Claude hears `AGENTS.md` when `CLAUDE.md` does not already bring it in.
- While planning, a command may look but nothing can be written.

Known limits: agy, grok and opencode cannot hear a message in the middle of a turn, so it stops the turn and comes next. Claude and Grok run commands that only look without asking, also in Ask first, and Grok counts `mkdir` and `touch` among them. a command that reaches Docker reaches past the sandbox. Codex keeps `.git` read-only, so its commits ask once. An http server set up in Taskmaster's own settings is not yet offered to Code.

## Stage 3. Review and ship without leaving

- Changes: this message, the thread, uncommitted, against a branch, one commit. Side by side or unified, words, whitespace, wrap, file tree, more lines around a change, and large diffs that stay smooth.
- Comments on lines, collected and sent together.
- Files: tree, viewer, quick edit that notices when the file changed on disk, open in the person's editor at the line.
- Git: choose, create and switch branches, start from the newest remote branch, move a thread to its own branch midway, pick files to commit, written commit message and pull request text, commit + push + pull request in one go with the hook output live.
- Pull request beside the thread: state, checks, CI log, comments, "fix this", watch, merge. A thread can begin on somebody's open one. Only the words of members and bots reach the agent by themselves; a stranger's wait for the person.
- Project actions (`taskmaster.yaml`, `t3.json`): setup on a new branch, dev, test. Several terminals with links, which survive a reload.
- Preview of the running app.
- Point at something in the preview: the agent gets the element, its words, its styles and, when the framework says so, the file it comes from.

## Stage 4. Fast hands

- Conversation: highlighted code, find in thread, copy, quote, plan card, pictures, large pastes as files, thousands of steps without slowing down.
- Message box: history with ↑, edit and reorder the queue, stash, `@` threads and `#` pull requests, warning on a pasted secret.
- Threads: palette over threads and actions, Ctrl+1–9, rename with F2, snooze, undo, put many away at once, pull request and terminal marks, mute, quiet view of steps.

## Stage 5. What T3 Code does not have

- `.flow`: on 160 past changes of this repository it names a right file first 21% of the time and within ten 61% (plain word search: 12% and 54%). Improve it on several repositories, use git history (files that change together) and measure whether agents really finish sooner with it. Give it to every engine as a tool, not only as a first hint.
- Bots work with coding threads (`code_*`). Done: start, read, go on, answer a question, stop; what comes after a piece of work is said with `then`, and the bot is woken for it. Permissions, passwords and full access stay with the person. A bot in AFK Mode does the same without asking.
- Going back never overwrites what the person changed. Kept, and made right by stage 1.
- Code on the phone. Done: threads, one thread with its work, changes, answers, limits and new threads, over the direct connection only. An administrator password is answered on the computer. An app older than 2.18.0 does not show it.

## Later, or not

Jira and Linear, forges besides GitHub (clone and push work today), remote machines over SSH, several repositories in one thread, thread groups, comparing models side by side, custom key bindings. They come when daily use asks for them.

## How it is built

- All screens, without exception, and the final word on every change: Claude. Backend pieces: agy (Gemini Neon, medium), one bounded piece each with its failing test, in its own git worktree, reviewed before it goes in.
- One heavy build at a time: the computer has 14 GB of memory and about 11 GB of free disk.
- After each stage: full tests, the drill, an install on the PC when no bot is working, and a note of what is still missing.
- The last test is use: from stage 3 on, Taskmaster itself is developed in Code, and what gets in the way is fixed first.

## Already in the repository

| Need | Where |
| --- | --- |
| Side by side diff, word changes, highlighting | `web/src/components/CodeDiff.tsx` |
| File tree and viewers | `web/src/files/` |
| Line comments | `web/src/run/reviewDrafts.ts` |
| Project actions, `t3.json`, trust | `crates/tm-daemon/src/project_config.rs`, `api/terms.rs` |
| Checks, comments, watching a pull request | `crates/tm-daemon/src/pr_loop.rs` |
| Preview, element picker | `crates/tm-daemon/src/preview.rs`, `web/src/run/LivePreview.tsx` |
| Forge accounts, clone, publish | `crates/tm-daemon/src/hosts.rs` |

The old screens' parts are moved to `web/src/next` and its tokens, never imported with their styles.
