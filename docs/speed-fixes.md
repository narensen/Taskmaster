# Speed fixes: open items from the bot rework

From Naren's computer-use history (114 sessions, 990 steps, Dec 2–8 2026) after `feat/bots-background`. Each section is sized to hand to one coding agent.

## 1. Screenshot cost (32% of action time)

**Observed.** 265 of 990 steps took a full screenshot, accounting for ~32% of action time. Some captures were 6.2 MB 1920×1080 PNGs. Steps averaged 7–19 s; the logs flagged 96 slow steps and 35 slow sessions.

**Likely root cause.** Every verify step captures the full screen at native resolution as lossless PNG, encodes it, and ships it to the model, even when only a small region changed or the action needed no visual check.

**Approaches**
- **Downscale + JPEG/WebP for the model.** Send ~1280px-wide, quality ~70. Large byte and latency win; small text gets harder to read, so keep full-res available on demand.
- **Region capture.** After a click or type, capture a crop around the target (e.g. 600×400) plus a tiny full-screen thumbnail. Cheapest per step; needs a fallback to full capture when the change is elsewhere (dialogs, navigation).
- **Skip-if-unchanged.** Hash a downscaled frame; if it matches the previous one, send "no visual change" text instead of the image. Near-free; must not hide slow-loading pages (pair it with a short wait-and-retry).
- **Prefer DOM/accessibility over pixels in Chrome.** When the CDP bridge is active, verify through DOM state and screenshot only on mismatch. Biggest win on browser tasks; doesn't help native apps.

## 2. Click coordinate scaling

**Observed.** Clicks missed because coordinates were computed for 1536×864 on a 1920×1080 screen (a 1.25× factor, typical of display scaling or a resized image).

**Likely root cause.** The model sees a resized screenshot (or the UI thumbnail) and returns coordinates in that image's space, but they are executed in physical screen pixels without converting back. HiDPI scale factors (Wayland/X11) can stack on top of that.

**Approaches**
- **Single source of truth for the coordinate space.** Store `{image_w, image_h, screen_w, screen_h, scale}` with every screenshot, and convert `x * screen_w / image_w` at execution. Simple and fixes the whole class of bugs; every capture path must record its metadata.
- **Tell the model the space.** Include "coordinates are in a W×H image" in the tool result and reject out-of-range values. Cheap guardrail; doesn't fix the conversion alone.
- **Detect the scale factor per session.** Query xrandr, Wayland output scale, or the CDP `devicePixelRatio` at session start, and log it. Catches HiDPI; it adds per-platform code.
- **Regression test.** A fixture with known image and screen sizes asserts that a click lands on the target. Prevents a repeat.

## 3. Skip the planner on small tasks

**Observed.** In the T3 Code head-to-head (same task, same model), Taskmaster took 99 s against 69 s, and 65 s of that was the planner (venv, `pip install pytest`, contracts) for a 30 s coding job. Input was ~189k tokens against ~131k.

**Likely root cause.** Every run goes through the full plan, contract and verify pipeline, regardless of size.

**Approaches**
- **Heuristic fast path.** Bypass the planner when the prompt is short (e.g. under 400 chars), names at most 1–3 files or one module, has no "and also" style multi-part asks, and the repo is small. Route straight to a single worker with a one-line plan. Cheap and predictable; misroutes some medium tasks.
- **Cheap classifier call.** A small-model, tool-less call that returns `single_unit | multi_unit` with a confidence score, falling back to the planner below the threshold. More accurate; adds ~1–2 s.
- **Escalate on demand.** Start on the fast path, and let the worker call `escalate_to_planner` if it discovers the task is bigger. Best average latency; needs a clean handover of partial work.
- **Defer environment setup.** Create the venv and install the test runner lazily at verify time, or reuse a cached venv. Helps both paths.

## 4. Quota retry and resume

**Observed.** 9 of 21 failed sessions hit provider quota or auth limits. In the head-to-head, a free DeepSeek run died after 4.5 minutes with "provider quota reached", and resume failed immediately.

**Likely root cause.** Quota and rate-limit errors are treated as terminal, and run state (plan, completed units, worktrees) isn't checkpointed in a way resume can pick back up.

**Approaches**
- **Classify errors.** Map 429s, `quota`, `rate limit` and `retry-after` to `Retryable{after}`, and auth or invalid-key errors to `Fatal`. Retry with exponential backoff and jitter, honoring `Retry-After`. Small change, big reliability win.
- **Checkpoint per unit.** Persist the plan, each unit's status, its branch or worktree, and its last tool result to `.taskmaster/runs/<id>/state.json` after every unit. `tm resume <id>` skips finished units and re-enters the stalled one. Moderate work; this is the real fix.
- **Provider fallback.** On quota, offer (or auto-pick, per setting) the next provider in the profile for the remaining units. Keeps runs alive; output style may shift mid-run.
- **Surface it in the job card.** Show "Paused: provider quota, retrying at 02:41" with Resume and Switch-provider actions, instead of "Failed". UI-only, pairs with the above.
