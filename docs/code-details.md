# Code: the small things

The plan (`code-plan.md`) says what is built. This says when it is good. Each line is something a person notices
in a day of work. A box is ticked only after the thing was seen working in the app with a real engine or the scripted
one, in both themes. A stage is not done while one of its boxes is open; what is left out is struck through with the reason.

## Delegated tasks (stage 2)

An agent hands a bounded piece of work to another agent, on any engine, and goes on. The person sees all of it.

The tools every engine gets (over the Taskmaster MCP server), only inside a coding thread:

- [x] `delegate`: task, title, engine, model, effort, own branch or same folder, wait or not. The answer says what happens next, so that no agent polls.
- [x] `engines`: what is installed, signed in, and which models and options there are. No guessing of names.
- [x] `task_result`, `task_cancel`, `task_say` (another message to the same helper, which still remembers).
- [x] A helper never gets more rights than the thread that started it. Helpers do not start helpers unless they are told to.
- [x] A helper on its own branch starts from the parent's commit, and the tool says when uncommitted edits stay behind.

How it behaves:

- [x] The parent wakes by itself when a helper is done, fails, hits a limit or has a question. Several that finish together make one wake.
- [ ] A question of a helper goes to the parent first; what the parent cannot know goes to the person. An answered question takes its wake back.
- [x] A yes that a helper needs shows in the parent's thread too, with the helper's name, and can be answered there.
- [x] Stop on the parent stops its helpers. Stop on one helper stops only that one, and the parent is told.
- [ ] A helper that hits a short limit waits and goes on; a long one is reported with its reset time.
- [ ] A restart of Taskmaster loses no helper and wakes no parent twice.
- [ ] Putting a parent away puts its helpers away. A parent with work going on cannot be put away by accident.

What the person sees:

- [x] A row in the conversation: engine's mark, title, what it does this moment, a running clock, and at the end the first line of its result.
- [ ] A click opens the helper beside the parent, with a way back; Ctrl+click opens it in the middle. One can write to it there.
- [x] A strip above the message box while helpers work: how many, how long, Stop for each.
- [x] Helpers sit under their parent in the list and do not crowd it.
- [x] The provider's own subagents show the same way, read only, and say so.
- [x] `@` names another engine: "let Codex look at this".
- [ ] `@` names another thread.
- [ ] Tokens of helpers are counted apart and in the total.

## Passwords and administrator commands (stage 2, bots and Code alike)

Everything the person allows can be done, and nothing they did not see.

- [x] An agent that needs `sudo` does not get stuck and does not say "run this yourself". A card comes: who asks, why, the exact command, a password field, **Run once** and **No**.
- [x] The password goes from the card to `sudo` and nowhere else. The agent never has it, not as text, file or handle. It is in no log, chat, history or notification.
- [x] The words on the card are the command that runs, letter for letter. A dangerous one says in plain words what it can break.
- [x] "Remember for 10 minutes" keeps it in memory for this thread or job only. Each command still asks for a yes.
- [x] A wrong password says so in the card and lets one try again. Stop ends the wait and the command.
- [x] Output appears as it comes, and the result goes back to the agent, which carries on by itself.
- [x] A key or token (npm, GitHub, an API) uses the same card, with a link to where one gets it. The agent gets only a mark that works once.
- [ ] The card waits as long as needed, in the thread and under Needs you, on the phone too when the app is open. Never from a lock screen, a call or a notification button.
- [ ] A list of what was run as administrator, when, for whom and how it ended.

## While the agent works (stage 2 and 4)

- [x] A step says what it did in words: "Read 3 files", "Edited basket.rs +4 −1", "Ran npm test · failed". Never a raw tool name when we know better.
- [x] A command shows its output as it comes, and can be opened, copied and wrapped.
- [ ] "Working" says since when, and what runs now. A background command (dev server, watch) stays visible with its own Stop after the turn.
- [x] The scroll follows only when one is at the end; a button with the count of new steps brings one back. Reading further up never jumps.
- [x] Opening a thread puts one where one left it, with a line at what is new.
- [x] The to-do list of the agent stays in sight, folded to the current step.
- [ ] Sending shows the message at once, before the service answers. A message that could not be sent stays in the box.

## The message box (stage 4)

- [x] Typing anywhere goes into the box. Focus is there when a thread opens. A draft survives closing the app, per thread, with its files.
- [x] Paste a picture and see it; click to enlarge. Long text becomes a file, Ctrl+Shift+V pastes it as text.
- [x] A folder or file dragged in becomes its path when it is in the project.
- [x] ↑ in an empty box brings what waits back into the box, or the last messages. What waits can change places.
- [x] `/` lists the engine's own commands with their hint, `$` its skills. The best match is chosen while one types; Tab and Enter take it.
- [x] A key or password that is pasted is noticed before it is sent.
- [x] The model picker: search, favourites, effort in one place, and it says what a change costs (a new session hears a summary).
- [x] A disabled button says why.

- [x] Marked words in the conversation go into the box as a quote.
- [x] Ctrl+S sets a draft aside and brings it back.
- [x] `#` names an open pull request of the project.

## The list (stage 4)

- [ ] What needs the person stands out from what works and what is done, also without colour.
- [x] Put away has Undo. Several at once by dragging over the checks.
- [x] Put off for an hour, until the evening, the morning or Monday; a question or an error wakes it.
- [x] A dot for a running terminal, a mark for the pull request and its checks.
- [x] Hover shows branch, engine, last words. Ctrl held shows 1–9.
- [x] Threads name themselves after the work, not after the first words, and the person's own name is never replaced.

## Changes, git, terminal (stage 3)

- [x] The diff keeps its place and its open files when new changes arrive.
- [x] A comment on lines is a card one can edit and take back; all go with the next message.
- [ ] Preparing a branch shows its steps and log, with "work in the project instead" when it takes long.
- [x] Commit, push and pull request show the step and the hook's words. A failure offers "let the agent fix it" with the log.
- [x] Every path in the app can be copied, opened in the editor at its line, and shown in the folder.
- [x] A link in a terminal opens; a stack trace line opens the file.
- [x] Reloading the app loses no terminal.

- [x] Something on the page in the preview is pointed at and goes along with where it stands, its styles, and its file when the framework says so.

## Everywhere

- [ ] Nothing jumps: numbers have their width, pictures their place, no layout moves after a click.
- [ ] Every action answers within 100 ms, also when the result takes longer.
- [ ] Each thing works by keyboard, has a name for a screen reader, and keeps the focus where one expects it.
- [ ] Lost connection: says so quietly, catches up by itself, and nothing is said twice.
- [ ] Words are plain. An error says what happened and what to do next.
- [ ] Empty places say what will be there and how to start.
