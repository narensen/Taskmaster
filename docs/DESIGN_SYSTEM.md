# Taskmaster Design System Guide

## Context and goals

**Design intent:** Taskmaster’s interface presents multi-agent coding and computer-use workflows in a calm, high-contrast monochrome workspace where layout geometry stays quiet, status color carries strict semantic meaning, and every interactive state is predictable across desktop and phone viewports.

- **Scope:** Applies to the React/TypeScript web application under [`web/src/`](../web/src) and all CSS rules appended to [`web/src/styles.css`](../web/src/styles.css).
- **Guiding principles:**
  - **Foundations first:** Components **must** consume semantic design tokens rather than introducing local hex values or one-off spacing.
  - **Append-only discipline:** New styles **must** be appended to [`web/src/styles.css`](../web/src/styles.css) rather than rewriting earlier sections; token overrides at the T3 obsidian layer ([`styles.css`](../web/src/styles.css#L7239-L7318)) act as the live source of truth.
  - **Clarity over ornament:** Monochrome surfaces (`--ink`, `--muted`, `--line`) handle hierarchy; semantic color is reserved strictly for status indicators, error banners, and diff figures. When an aesthetic preference reduces contrast or hides focus, accessibility **must** win.

---

## Design tokens and foundations

All UI tokens are defined in `:root` (dark default) and `.theme-light` in [`web/src/styles.css`](../web/src/styles.css#L9-L113) with active monochrome/obsidian refinements at [`styles.css`](../web/src/styles.css#L7239-L7318).

### Color & Surface Tokens

| Role | Token | Dark (`:root` override) | Light (`.theme-light` override) | Usage |
| --- | --- | --- | --- | --- |
| App canvas | `--bg` | `#000000` | `#fcfcfc` | Primary viewport and titlebar background |
| Sidebar surface | `--bg-side` | `#000000` | `#f7f7f8` | Persistent left navigation rail |
| Sunken well | `--bg-sunken` | `#070709` | `#f3f3f5` | Inputs, code blocks, segmented/switch tracks |
| Elevated surface 1 | `--bg-elev` | `#0e0e11` | `#ffffff` | Cards, gallery tiles, banners, popup shells |
| Elevated surface 2 | `--bg-elev-2` | `#141418` | `#ffffff` | Default controls, nested empty-state icons |
| Hover / Active fill | `--bg-hover` / `--bg-active` | `#18181c` / `#202025` | `#ededf0` / `#e4e4e8` | Explicit pointer/selected state fills |
| Primary / Secondary ink | `--ink` / `--ink-2` | `#f1f3f7` / `#d1d1d8` | `#18181b` / `#3f3f46` | Headings, body copy, labels |
| Muted ink | `--muted` | `#9a9aa6` | `#52525b` | Captions, metadata, placeholder baseline |
| Hairlines | `--line` / `--line-strong` | `rgba(255,255,255,0.08)` / `0.14` | `rgba(0,0,0,0.085)` / `0.15` | Card borders, dividers, control outlines |
| Primary accent | `--accent` / `--accent-ink` | `#e4e4ec` / `#000000` | `#18181b` / `#ffffff` | Selected accents, active checkmarks |
| Status: Good / Bad / Ask | `--good` / `--bad` / `--ask` | `#34d399` / `#f87171` / `#fbbf24` | `#047857` / `#b91c1c` / `#92400e` | Semantic dots, badges, destructive actions, alert hints |

- **Semantic over raw:** You **must** reference `--ink`, `--muted`, `--line`, `--bg-elev`, `--good`, `--bad`, and `--ask` instead of raw `#hex` or `rgba()` literals.
  - *Don’t:* `background: #141418; color: #f87171;`
  - *Do:* `background: var(--bg-elev-2); color: var(--bad);`
- **No decorative fills on dark surfaces:** You **must** keep dark mode chrome strictly monochrome; status colors (`--good`, `--bad`, `--ask`, `--sym-*`) **must** only color status dots, text badges, error borders/tints (`.problem`), icons, and diff lines—never generic card backgrounds or accent pills.
  - *Don’t:* Add colored background pills on `.badge` or blue brand gradients on buttons.

### Typography, Spacing, Radii, Elevation & Motion

- **Type families:** `--sans` (`"Inter", ui-sans-serif, ...`) for UI chrome (`line-height: 1.55`); `--mono` (`ui-monospace, "SF Mono", "JetBrains Mono", ...`) at `12px` for code, paths, and shortcuts (`code`, `.mono`, `.path`, `.pre`, `.diff-lines`).
- **Type scale:** `--fs-xs` (`11px`), `--fs-sm` (`12px`), `--fs` (`13px` default; `12px` under `.density-compact`), `--fs-md` (`14px`), `--fs-lg` (`16px` — `h2`), `--fs-xl` (`20px`), `--fs-2xl` (`24px` — `h1`, `.page-head h1`), `--fs-3xl` (`30px`). Numeric columns and counters **must** use `.tabular` (`font-variant-numeric: tabular-nums`) to avoid horizontal layout jitter during live updates.
- **4px spacing rhythm & control heights:** `--s1` (`4px`), `--s2` (`8px`), `--s3` (`12px`), `--s4` (`16px`), `--s5` (`24px`), `--s6` (`32px`), `--s7` (`48px`), with `--gap: 12px` (`8px` in `.density-compact`). Control heights are `--h-ctl-sm` (`26px`), `--h-ctl` (`30px`, `28px` compact), and `--h-ctl-lg` (`36px`).
  - *Trade-off:* Default `--h-ctl: 30px` preserves high information density on desktop run panes while `@media (max-width: 900px)` expands touch targets (`.nav a` to `40px` height; `.card-actions button.icon` to `10px` padding) to avoid desktop bloat without sacrificing mobile usability.
- **Radii & Elevation:** `--r-xs` (`4px`), `--r-sm` (`6px`), `--r` (`8px`), `--r-lg` (`12px`), `--r-xl` (`16px`). Three elevation shadows: `--shadow-1` (controls/cards), `--shadow-2` (floating cards/popups), and `--shadow-pop` (modal/dropdown overlays).
- **Motion & Performance:** `--t-fast: 120ms`, `--t-base: 180ms`, `--ease: cubic-bezier(0.32, 0.72, 0, 1)`. Animations **should** only animate compositor properties (`opacity`, `transform`). Never animate `transform` on Radix popovers ([`SKILL.md`](../.agents/skills/web-ui/SKILL.md#L12)); fade opacity only (e.g., `tm-pop-fade`).
- **Breakpoints:**
  - `max-width: 900px` ([`styles.css`](../web/src/styles.css#L2742)): collapses `.shell` from fixed `256px` sidebar + main to top sticky `.topbar` (`52px` + `env(safe-area-inset-top)`) + slide-out `.side` drawer (`min(312px, 86vw)`), stacks `.grid.two` and `.grid.three` into 1 column, and hides `.settings-toc`.
  - `max-width: 560px` / `480px`: wraps `.run-head` and forces `.gallery` to 1 column at `<=480px`.

---

## Component-level rules (anatomy, variants, states, responsive behavior)

### 1. Buttons & Action Controls

Implemented globally on `button` and `.button` ([`styles.css`](../web/src/styles.css#L197-L275), [`L7337-L7385`](../web/src/styles.css#L7337-L7385)).

- **Anatomy:** Inline flex row (`gap: 6px`, optional leading/trailing Lucide icon at `1.75` stroke + label text), `border-radius: var(--r)`, `min-height: var(--h-ctl)`, `padding: 0 12px`, `font-size: var(--fs)`, `font-weight: 500`.
- **Variants:**
  - *Default (secondary):* `var(--bg-elev-2)` surface, `1px solid var(--line-strong)`, `var(--ink)` label, `var(--shadow-1)`.
  - *`.primary`:* High-contrast `var(--ink)` fill with `var(--bg)` text (`font-weight: 600`) for one primary CTA per view/dialog.
  - *`.ghost`:* Transparent surface/border until hovered, `var(--muted)` default text; for toolbar, dismiss, and secondary row actions.
  - *`.danger`:* `var(--bad)` text on transparent fill; hover reveals `var(--bg-hover)` and `var(--line-strong)` (or faint red border/tint). Never make destructive buttons `.primary` inside routine forms—pair destructive changes with `undoable()` toast ([`overlay.tsx`](../web/src/overlay.tsx#L56-L72)) instead of extra confirmation clicks where reversible.
  - *`.icon`:* Compact square/icon-only button (`padding: 4px`, `border-radius: var(--r-sm)`); **must** include `aria-label`.
  - *Size modifiers:* `.small` (`--h-ctl-sm: 26px`, `padding: 0 9px`, `--fs-sm`), `.large` (`--h-ctl-lg: 36px`, `padding: 0 16px`, `--fs-md`).
- **Explicit States:**
  - *Default:* Tokenized surface + border above.
  - *Hover:* `var(--bg-active)` or `var(--bg-hover)` (never dimmed opacity).
  - *Focus-visible:* Double-ring halo `0 0 0 2px var(--bg), 0 0 0 3.5px color-mix(in srgb, var(--ink) 45%, transparent)` (`.theme-light` / `var(--accent-glow)`).
  - *Active:* `transform: scale(0.975)` compositor-only press feedback.
  - *Disabled:* `opacity: 0.42`, `cursor: not-allowed`, no active scale or hover highlight.
  - *Loading (via `useAction()` busy flag):* Swap or prefix content with `<span className="spin" />` / `<Spinner />` and set `disabled` to block double submission.
- **Interaction (Keyboard / Pointer / Touch):** Supports `Enter`/`Space` activation; native `<button type="button">` **must** be used for non-submit controls. Under `<=900px`, row `.icon` controls expand padding to `8px–10px` and stay visible (`.card-actions { opacity: 1 }`) because touch screens lack hover.
- **Edge cases:** Buttons set `white-space: nowrap`; on narrow toolbars wrap button groups in `.row.wrap.gap` (`8px` gap) rather than letting labels truncate mid-word.

### 2. Form Inputs, `Field`, and `Switch`

Implemented via `input`, `select`, `textarea` ([`styles.css`](../web/src/styles.css#L277-L343)) and `Field` / `Switch` ([`ui.tsx`](../web/src/ui.tsx#L100-L199)).

- **Anatomy:**
  - `Field`: `<label className="field">` with `gap: 6px`, top `.label` (`--ink-2`, `--fs-sm`), control slot on `--bg-sunken`, and optional `.hint` (`--muted`, `--fs-sm`).
  - `Switch`: `<button type="button" role="switch" aria-checked={on} aria-label={label}>` (`32px × 18px` pill track on `--bg-sunken`, `12px × 12px` `.switch-knob`).
- **States:**
  - *Default:* `1px solid var(--line-strong)` on `var(--bg-sunken)`, `--r` radius, `padding: 5px 10px`.
  - *Hover:* Border darkens/brightens via `color-mix(in srgb, var(--ink) 18%, transparent)` (`border-color: var(--muted)` on `Switch`).
  - *Focus / Focus-visible:* `border-color: var(--line-strong)`, outer `0 0 0 2px color-mix(in srgb, var(--ink) 16%, transparent)` (or `var(--accent-glow)`).
  - *Checked / On:* `Switch.on` fills track with `--ink-2` (dark) or `--accent` (light) and translates `.switch-knob` via `translateX(14px)`.
  - *Disabled / Error:* `opacity: 0.45` + `cursor: not-allowed` when disabled; render validation failures right beneath the control inside `.problem` / `.error-line` (`--bad`), never only as red placeholder text.
- **Interaction & Edge cases:** `Field` uses `<label>` wrapping so pointer/touch taps on the label focus the input automatically; `Switch` responds to `Space` and `Enter` natively as a `<button>`. Long inputs inside flex rows **must** keep `min-width: 0` (set globally on `input, select, textarea`) and use `.grow` when stretching beside action buttons.

### 3. Tabs & Segmented Controls (`.tabs`, `.seg`, Settings Tab Bar)

Implemented via `Tabs` ([`ui.tsx`](../web/src/ui.tsx#L73-L98)) and `.seg` / `.settings-bar-*` ([`styles.css`](../web/src/styles.css#L362-L385), [`L958-L969`](../web/src/styles.css#L958-L969), [`L13600-L13639`](../web/src/styles.css#L13600-L13639)).

- **Anatomy & Variants:**
  - `Tabs`: `role="tablist"` row separated by `1px solid var(--line)` bottom border, holding `role="tab"` buttons (`aria-selected`) and optional tabular `.count`.
  - `.seg`: Enclosed pill container (`--bg-sunken`, `1px solid var(--line)`, `padding: 2px`, `gap: 2px`) for compact 2–4 option mode switches (e.g., Dark/Light theme, Virtual/Host mode).
  - Animated underline bars (like `.settings-bar-tabs`): Horizontal scrollable strip (`scrollbar-width: none`) with a GPU `transform: translateX(...) scaleX(...)` `.settings-bar-indicator` (`2px` height in `--ink`).
- **Trade-off:** Prefer `Tabs` (lightweight underline/tint) for page sub-views and `.seg` for compact state toggles; do not place >5 options inside `.seg` because `.seg` does not wrap nicely on `360px–480px` phones.
- **States & Keyboard:** Unselected items use `var(--muted)`; hover uses `var(--bg-hover)` + `var(--ink)`; active (`.on` / `aria-selected="true"`) uses `var(--accent-soft)` or `var(--bg-active)` with `font-weight: 600`; focus-visible retains `var(--accent-glow)` without clipping inside overflow containers.

### 4. Status Indicators & Async State Surfaces (`Dot`, `Badge`, `Loading`, `Empty`, `Problem`)

Implemented in [`ui.tsx`](../web/src/ui.tsx#L5-L61) and [`styles.css`](../web/src/styles.css#L807-L902).

- **Anatomy & Tokens:**
  - `Dot` (`7px × 7px` circle, `aria-hidden`) + `Badge` (inline plain text `--fs-xs`, zero border, zero background pill): `--good` (`done`), `--bad` (`failed`), `--ask` (`needs human` / waiting), `--accent` (`busy`, pulsing `1.6s` opacity), `--muted` (`idle` / `quiet`).
  - `Loading`: `role="status"` container with `aria-label` holding staggered `.skeleton` bars (`14px` height, `10px` gap; `.tall` is `64px` with `--r-lg`) animated via `tm-shimmer` (`--bg-hover` to `--bg-active`).
  - `Empty`: Centered grid (`padding: var(--s7) var(--s5)`, `1px dashed var(--line-strong)`, `--r-xl`, `var(--tint)`), holding `40px` `.empty-ico`, concise `<strong>` title (`--fs-md`), `<p>` capped at `46ch` measure, and optional `.empty-actions` recovery CTA.
  - `Problem`: `role="alert"` flex banner (`8px 12px` padding, `--r` radius, `8%` `--bad` surface tint, `28%` `--bad` hairline border) with `15px` `CircleAlert` icon (`aria-hidden`), `overflow-wrap: anywhere` message, and optional right-aligned `Try again` (`ghost small`) button.
- **State Continuity:** Every async panel **must** handle loading (`Loading` with matching row heights so content does not jump on arrival), empty (`Empty` with next step), and failure (`Problem` with retry callback or typed limit actions `Switch`/`Retry`). On polling intervals, `useLoad()` preserves previous object identity via JSON comparison so matching polls never trigger visual flicker.

### 5. Overlays, Context Menus, Toasts & Intervention Dialogs

Implemented in [`overlay.tsx`](../web/src/overlay.tsx) and [`styles.css`](../web/src/styles.css#L8560-L8623), [`L13679-L13827`](../web/src/styles.css#L13679-L13827).

- **Anatomy:**
  - *Dropdown / Select popovers (`.select-pop`):* `--bg-elev`, `1px solid var(--line-strong)`, `--shadow-pop`, fading in via `opacity` only (`tm-pop-fade 110ms`).
  - *Global Intervention Pop-up (`.comp-global-popup`):* Fixed bottom-right (`right: 18px; bottom: 18px; width: min(400px, calc(100vw - 24px)); z-index: 88`), showing reason, optional screenshot thumbnail (`.comp-global-popup-shot`), one-click `.comp-handoff-opt` choices, and inline reply form.
  - *Fullscreen Virtual Preview (`.comp-fullscreen-backdrop`):* `position: fixed; inset: 0; z-index: 95; background: rgba(8, 8, 9, 0.94)` with sticky header bar, flexible `object-fit: contain` stage, and keyboard/handoff footer.
- **Interaction & Responsive Behavior:** Popovers and overlays **must** close on `Escape`, support keyboard arrow navigation/focus management, and fit within `calc(100vw - 24px)` on `360px` phones. Toasts stay bottom-right (`visibleToasts={4}`, `gap={8}`, `offset={16}`) and offer 5s `Undo` (`Cmd/Ctrl+Z` via `undoLatest()`) for destructive actions.

---

## Accessibility requirements and testable acceptance criteria

1. **Contrast Thresholds (WCAG AA):** Primary copy (`--ink` `#f1f3f7` on `#0e0e11` and `#18181b` on `#ffffff`) and muted labels (`--muted` `#9a9aa6` on `#0e0e11` and `#52525b` on `#fcfcfc`) **must** achieve `>= 4.5:1` for normal text (`--fs: 13px`) and `>= 3:1` for boundaries/icons (`--line-strong`). Never use opacity below `0.62` on readable text (non-disabled `.skill-row.off` uses `0.62`; lower opacity is reserved exclusively for `:disabled` states at `0.42–0.45`).
   - *Acceptance check:* Computed contrast ratio check passes `>= 4.5:1` for `.muted`, `button.ghost`, and `input::placeholder` text against adjacent `--bg` / `--bg-elev` tokens in both dark and `.theme-light` themes.
2. **Keyboard Navigation & Visible Focus:** Every interactive control **must** be reachable via `Tab` and retain a visible `:focus-visible` ring (`>= 2px` offset ring or outline, never `outline: none` without a `box-shadow` replacement).
   - *Acceptance check:* Playwright or keyboard walk hits every button, link, tab, switch, and popup close control in DOM order, and `getComputedStyle(el, ':focus-visible').boxShadow` (or `outlineStyle`) is non-`none`.
3. **ARIA Roles & Live Regions:** Tabs **must** declare `role="tablist"`, `role="tab"`, and `aria-selected`; switches **must** declare `role="switch"` and `aria-checked`; `Loading`/`Empty` **must** use `role="status"`; `Problem` **must** use `role="alert"`; modal/fullscreen overlays **must** support `Escape` dismissal and accessible dialog roles.
   - *Acceptance check:* Automated role queries (`getByRole('tab', { selected: true })`, `getByRole('switch')`, `getByRole('alert')`) resolve cleanly without relying on `div onClick` handlers.
4. **Reduced Motion Compliance:** Under `@media (prefers-reduced-motion: reduce)` or `.no-motion` ([`styles.css`](../web/src/styles.css#L2840-L2854)), all transitions and animations **must** resolve immediately (`transition: none`, `animation: none`).
   - *Acceptance check:* Rendering with `emulateMedia({ reducedMotion: 'reduce' })` yields `animationName: 'none'` on `.dot.busy` and `.skeleton`, and instant indicator snaps on tab switches.
5. **Text & Viewport Resilience:** Pages **must** render without horizontal document overflow at `360px` mobile width (`document.documentElement.scrollWidth <= window.innerWidth`), and dynamic titles/paths **must** apply `.clip` or `.break` (`overflow-wrap: anywhere`).
   - *Acceptance check:* E2E check at `360×640` and `1280×800` reports zero horizontal overflow across Home, Settings, Computer, and Run detail views.

---

## Content and tone standards with examples

Copy **must** be concise, active, plain-spoken, and honest about system state (especially tool failures, limits, and waiting prompts):

- **State facts, never invent progress:** Show a tool result or limit notice only when the backend reported one. Quote reset times verbatim when available on typed limits, paired with explicit recovery buttons (`Switch`, `Retry`, `Try again`).
- **Action-oriented button labels:** Start buttons with clear verbs (`Open Computer`, `Full screen`, `Try again`, `Capture`) rather than vague nouns.
- **Concrete microcopy pairs:**
  - *Loading status:*
    - **Do:** `<Loading label="Loading run history" />`
    - **Don’t:** `"Please wait while we fetch your awesome workspace data..."`
  - *Error banner (`Problem`):*
    - **Do:** `"Could not connect to Virtual Chrome on 127.0.0.1:9222. Start a virtual session or check logs."` + `[Try again]`
    - **Don’t:** `"Something went wrong! (Error 500)"`
  - *Empty state (`Empty`):*
    - **Do:** Title: `"No runs yet"` / Body: `"Describe a task above to plan pages and build in isolated worktrees."`
    - **Don’t:** `"Nothing to see here ¯\\_(ツ)_/¯"`
  - *Human intervention / Clarification:*
    - **Do:** `"Which Shyam contact should I message on LinkedIn?"` + one-click `.comp-handoff-opt` buttons
    - **Don’t:** `"User input needed to proceed with workflow execution step 4."`

---

## Anti-patterns and prohibited implementations

Every **must** rule pairs with concrete prohibited patterns and migration guidance for existing CSS/TSX in Taskmaster:

1. **Colored chrome & badge pills in dark mode**
   - *Prohibited:* Adding solid colored fills (`background: rgba(52, 211, 153, 0.15)`) to `.badge`, navigation active items, or primary dark CTA buttons, or adding blue links/focus glows.
   - *Migration note:* Early CSS rules defined pill styles for `.badge` and verdigris (`#0b6b62`) light accent ([`styles.css`](../web/src/styles.css#L92)); current active tokens at [`styles.css`](../web/src/styles.css#L7239-L7318) override badges to inline text (`border: 0; padding: 0`) and set light `--accent` to `#18181b`. When updating components, keep `.badge` as unboxed semantic text paired optionally with `<Dot />`.
2. **Animating `transform` on Radix popovers**
   - *Prohibited:* Adding `scale()` or `translateY()` keyframes to Radix `DropdownMenu` / `Select` / `Popover` content containers (breaks Radix Popper positioning math).
   - *Migration note:* Animate `opacity` only (`tm-pop-fade`).
3. **Rewriting earlier CSS blocks or using un-tokenized literals**
   - *Prohibited:* Editing middle lines of [`web/src/styles.css`](../web/src/styles.css) or adding hardcoded `#111`, `#ccc`, `10px`/`18px` magic spacing where `--bg-elev`, `--ink-2`, `--s2`, `--s4` exist.
   - *Migration note:* [`styles.css`](../web/src/styles.css) still contains legacy pre-T3 `:root` declarations (lines `9-103`) and older `outline: 2px solid var(--accent)` focus blocks (lines `3033-3041`); leave them intact to avoid cascading regressions and **append** overrides at the bottom of the file, referencing semantic tokens (`--r`, `--line-strong`, `--s3`). Lines `13653-13826` include a few fixed pixel radii/colors (`rgba(8,8,9,0.94)`, `12px`); migrate those to `var(--bg)`/`var(--r-lg)` when next touching Computer popup styles.
4. **Hiding failure behind optimistic `Done` or missing recovery controls**
   - *Prohibited:* Rendering a page or section without handling `loading` (layout shift), `error` (`Problem`), or `empty` (`Empty`), or using clickable `<div>` elements instead of `<button type="button">` / `<a href>`.
5. **Recomputing or animating layout geometry on hot paths**
   - *Prohibited:* Animating `width`, `height`, `left`, or `top` on tab indicators or cards, or polling without diff suppression (`useLoad` handles equal-JSON suppression automatically).

---

## QA checklist

Run through these concrete checks during code review before merging any change to [`web/src/`](../web/src):

- [ ] **Tokens only:** Diff introduces zero raw color hexes/rgba literals (except documented token definitions or media backdrops) and zero off-grid spacing values outside the `4px` scale (`--s1`..`--s7`).
- [ ] **Append-only CSS:** Changes to [`web/src/styles.css`](../web/src/styles.css) are strictly appended at the end of the file, not rewriting earlier rules.
- [ ] **Monochrome discipline:** Dark mode introduces zero colored surfaces/fills; status colors (`--good`, `--bad`, `--ask`, `--sym-*`) appear only on status text, dots, icons, `.problem` alert tints, or diffs.
- [ ] **Async state completeness:** Every data-driven component handles `loading` (`<Loading />`), `error` (`<Problem onRetry={...} />`), and `empty` (`<Empty />`) using shared primitives from [`web/src/ui.tsx`](../web/src/ui.tsx).
- [ ] **Explicit control states:** Every new interactive class styles `:hover`, `:focus-visible`, `:active`, and `:disabled` explicitly without disabling focus outlines unless replaced by `box-shadow`.
- [ ] **Semantics & Keyboard:** Clickable actions use native `<button type="button">` or `<a>`; icon-only buttons carry `aria-label`; custom tabs/switches/dialogs implement `role`, `aria-selected`/`aria-checked`, and `Escape` dismissal.
- [ ] **Radix & motion rules:** Popovers fade `opacity` only (no `transform` animations); custom keyframe animations respect `@media (prefers-reduced-motion: reduce)` and `.no-motion`.
- [ ] **Responsive & overflow safety:** Dynamic labels/paths use `.clip` or `.break`; numeric columns use `.tabular`; layout fits cleanly at `360px` width without horizontal scroll (`scrollWidth <= innerWidth`).
- [ ] **Verification:** `npm run typecheck --prefix web` passes (`0` errors), and Playwright tests verify interactive flows across both themes/pages reading shared state.
