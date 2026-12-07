# 001 — Draw a status rule in the existing palette

- **Status**: TODO
- **Commit**: cf9b266
- **Tree note**: The entrance block this plan edits is uncommitted, at the end of `web/src/styles.css`, under the comment `Entrances that were popping in`. If that comment is not in the file, STOP. Do not recreate those entrances.
- **Severity**: MEDIUM
- **Category**: Cohesion & tokens
- **Estimated scope**: 1 file (`web/src/styles.css`), about 80 lines added, 2 rules replaced

## Problem

Taskmaster is pitch black. The live law is the comment at the top of `web/src/styles.css`:

```css
/* web/src/styles.css:1 — current */
/* Taskmaster design system.
   Pitch black on every page. Ubuntu Mono is the only face.
   Page, sidebar, and cards are #000000. Lines are #1F1F1F / #2A2A2A.
   Ink is #E6E6E6. A selected control is ink on black, never a light fill. */
```

The only colors that mean something are the tokens in `:root` (same file, lines 17–35):

- `--ink: #E6E6E6` — the bright line
- `--line: #1F1F1F` and `--line-strong: #2A2A2A` — structure
- `--good: #16A34A`, `--bad: #F87171`, `--ask: #D97706` — status only

The four new entrances (confirm, approval dock, handoff, toast) arrive with opacity and transform and no color. The delete button does the opposite: it paints a solid red slab, which this palette does not use for chrome.

```css
/* web/src/styles.css:11060 — current */
button.tm-confirm-danger {
  background: var(--bad);
  border-color: transparent;
  color: var(--bg);
  font-weight: 600;
}
button.tm-confirm-danger:hover:not(:disabled) {
  background: var(--bad);
  opacity: 0.9;
}
```

```css
/* web/src/styles.css:10578 — current */
.comp-handoff-card {
  padding: 12px 14px;
  border-radius: var(--r-lg);
  border: 1px solid color-mix(in srgb, var(--ask) 45%, var(--line));
  background: var(--bg-elev);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
```

```css
/* web/src/styles.css:3214 — current */
.toast {
  display: flex;
  align-items: flex-start;
  flex-wrap: wrap;
  gap: 4px 10px;
  width: var(--width);
  padding: 10px 12px;
  border: 1px solid var(--line-strong);
  background: var(--bg-elev-2);
  color: var(--ink);
  border-radius: var(--r-lg);
  box-shadow: var(--shadow-pop);
  font-size: var(--fs);
}
```

The approval dock (`web/src/styles.css:6153`) is already `position: relative; overflow: hidden` and its amber is only the icon, the timer text, and `.approval-dock-bar-fill` (`background: var(--v-amber)`, and `--v-amber` is `var(--ask)`). Its border is `var(--v-amber-bd)`, which is `var(--line)`. Leave that bar alone. It is the clock, not the entrance.

Motion tokens to extend, not replace (`web/src/styles.css:82`):

```css
--t-fast: 120ms;
--t-base: 200ms;
--ease: cubic-bezier(0.22, 1, 0.36, 1);
```

## Target

One idea, named the pen rule. A 1px line in a palette token draws from the left as the surface arrives and draws back out as it leaves. `scaleX` only, so it stays on the compositor. No new colors, no glow, no gradient, no second curve.

Which token, and why:

| Surface | Frequency | Rule color | Duration |
| --- | --- | --- | --- |
| Neutral confirm | Occasional | `var(--ink)` | `var(--t-base)` |
| Danger confirm (card contains `.tm-confirm-danger`) | Occasional | `var(--bad)` | `var(--t-base)` |
| Approval dock | Tens/day | `var(--ask)` | `var(--t-fast)` |
| Handoff card | Rare | `var(--ask)` | `var(--t-base)` |
| Toast, no type | Occasional, can repeat | `var(--line-strong)`, static, no draw | none |
| Toast `data-type="error"` | Occasional | `var(--bad)`, static | none |
| Toast `data-type="success"` | Occasional | `var(--good)`, static | none |
| Toast `data-type="warning"` | Occasional | `var(--ask)`, static | none |

Toasts already slide on Sonner's own `transform` / `--y` (`400ms ease`, exit back down). Do not put `scaleX` on the toast or on a pseudo that would fight that. A static 2px left rule rides the existing slide. Default toasts stay on `--line-strong` so a copy toast does not flash status color.

Danger button, static, same palette:

```css
button.tm-confirm-danger {
  background: transparent;
  border-color: color-mix(in srgb, var(--bad) 55%, var(--line));
  color: var(--bad);
  font-weight: 600;
}
button.tm-confirm-danger:hover:not(:disabled) {
  background: var(--bg-hover);
  border-color: var(--bad);
  color: var(--bad);
  opacity: 1;
}
```

Pen rule CSS to append at the end of `web/src/styles.css`, after the existing entrance block. Do not edit the `@starting-style` block that already moves the cards. The pseudo has its own.

```css
/* Pen rule. A 1px palette line draws with the entrance.
   Ink is neutral. --bad is destroy. --ask is a person or a permission.
   Toasts do not draw; they only wear a static left rule. */

.tm-confirm-card,
.comp-handoff-card {
  position: relative;
}
.tm-confirm-card::before,
.approval-dock::before,
.comp-handoff-card::before {
  content: "";
  position: absolute;
  top: 0;
  left: var(--r-lg);
  right: var(--r-lg);
  height: 1px;
  pointer-events: none;
  transform: scaleX(1);
  transform-origin: left center;
}
.tm-confirm-card::before {
  background: var(--ink);
  transition: transform var(--t-base) var(--ease);
}
.tm-confirm-card:has(.tm-confirm-danger)::before {
  background: var(--bad);
}
.approval-dock::before {
  background: var(--ask);
  transition: transform var(--t-fast) var(--ease);
}
.comp-handoff-card::before {
  background: var(--ask);
  transition: transform var(--t-base) var(--ease);
}
.tm-confirm-card[data-ending-style]::before {
  transform: scaleX(0);
}
@starting-style {
  .tm-confirm-card::before,
  .approval-dock::before,
  .comp-handoff-card::before {
    transform: scaleX(0);
  }
}

.toast::before {
  content: "";
  position: absolute;
  top: var(--r-lg);
  bottom: var(--r-lg);
  left: 0;
  width: 2px;
  background: var(--line-strong);
  pointer-events: none;
}
[data-sonner-toast][data-type="error"]::before { background: var(--bad); }
[data-sonner-toast][data-type="success"]::before { background: var(--good); }
[data-sonner-toast][data-type="warning"]::before { background: var(--ask); }
```

Reduced motion, in the same append, after the rules above. Opacity only. The in-app `.no-motion` switch must still kill this, so every selector excludes it. These declarations need `!important` because `web/src/styles.css` around line 8294 sets `transition: none !important` on `*` under `prefers-reduced-motion`.

```css
@media (prefers-reduced-motion: reduce) {
  .shell:not(.no-motion) .tm-confirm-card::before,
  .shell:not(.no-motion) .approval-dock::before,
  .shell:not(.no-motion) .comp-handoff-card::before {
    transform: none !important;
    transition: opacity var(--t-fast) var(--ease) !important;
  }
}
@media (prefers-reduced-motion: reduce) {
  @starting-style {
    .shell:not(.no-motion) .tm-confirm-card::before,
    .shell:not(.no-motion) .approval-dock::before,
    .shell:not(.no-motion) .comp-handoff-card::before {
      transform: none;
      opacity: 0;
    }
  }
}
```

Handoff border, replace the ask mix so the amber lives only in the moving rule and the existing `.comp-handoff-pill` (`color: var(--ask)` stays):

```css
.comp-handoff-card {
  border: 1px solid var(--line-strong);
}
```

Keep every other property on `.comp-handoff-card` as it is. Change only `border`.

## Repo conventions to follow

- Colors are tokens. Never write `#F87171`, `#D97706`, `#16A34A`, or `#E6E6E6` in the new rules. Use `var(--bad)`, `var(--ask)`, `var(--good)`, `var(--ink)`, `var(--line)`, `var(--line-strong)`.
- Durations and the curve are `var(--t-fast)`, `var(--t-base)`, and `var(--ease)`. Do not add `--ease-out`.
- Exemplar of a transform entrance already in this file: the block that starts `/* Entrances that were popping in`. Match that comment style and those tokens.
- Exemplar of status color used as a mark, not a fill: `.approval-dock-ico { color: var(--v-amber); }` at `web/src/styles.css:6172`, with `--v-amber: var(--ask)` at line 5326.

## Steps

1. In `web/src/styles.css`, replace the two `button.tm-confirm-danger` rules at line 11060 with the target danger-button CSS. Do not change `.tm-confirm-card` layout, copy, or the confirm component in `web/src/overlay.tsx`.
2. On `.comp-handoff-card` at line 10578, change the border to `1px solid var(--line-strong)`. Leave padding, radius, background, display, and gap.
3. Append the pen-rule CSS and the reduced-motion carve-out from Target at the end of `web/src/styles.css`, after the existing entrance block. Do not rewrite that block's card, dock, or handoff transforms.
4. Do not set `position` on `.toast` or `[data-sonner-toast]`. Sonner already sets `position: absolute` on the toast, which is the containing block for `::before`.

## Boundaries

- Do NOT touch `web/src/overlay.tsx`, `ApprovalDock.tsx`, `AssistantWorkspace.tsx`, `Flow.tsx`, or `BotEditorModal.tsx`.
- Do NOT animate `.plan-fold`, `.bot-creator-advanced`, `.comp-thought-stream`, the command palette, press scale, chat turns, or the approval timer bar (`.approval-dock-bar-fill` stays `transition: width 1s linear`).
- Do NOT add a library, a keyframe, a gradient, a box-shadow glow, or a new custom property.
- Do NOT set `transition: all`.
- Do NOT use `scale(0)` on the card. The rule's `scaleX(0)` is the line disappearing, not the surface.
- If the entrance comment is missing, or a selector in Steps does not match, STOP and report. Do not improvise.

## Verification

- **Mechanical**: from `web/`, `npx tsc -b --pretty false` exits 0. This change is CSS only; tsc should be unaffected. No new hex literals: `grep -n "#F87171\\|#D97706\\|#16A34A\\|#E6E6E6" web/src/styles.css` may still hit the `:root` block and must not hit the pen-rule block at the end of the file.
- **Feel check**:
  - Open a delete confirm. The card still fades and settles from `scale(0.96)`. A 1px `--bad` line draws left to right across the top in 200ms. The Delete button is black with red type and a red-tinted border, not a solid red slab. Cancel leaves the line drawing back to the left as the card fades.
  - Open a non-danger confirm. The same line is `--ink`, not red.
  - When an approval dock mounts, a 1px `--ask` line draws in 120ms. The amber timer bar still shrinks on its own 1s linear width. The dock does not bounce.
  - When a handoff card mounts, a 1px `--ask` line draws in 200ms. The card border is the same gray as other cards. The pill text stays amber.
  - A normal toast slides up from the bottom with a gray left tick. An error toast uses `--bad`, a success toast `--good`, a warning toast `--ask`. Spamming toasts does not restart a keyframe; Sonner's transition retargets.
  - In DevTools Animations, set playback to 10%. The rule's `scaleX` and the surface's opacity finish together. The rule never scales the type.
  - Rendering panel, `prefers-reduced-motion: reduce`: the line is present immediately (no sideways draw) and may fade. Turn on the in-app motion switch that adds `.no-motion`: the line does not animate at all.
- **Done when**: the four surfaces use only `--ink`, `--line-strong`, `--bad`, `--ask`, and `--good` for the new marks, the danger button is no longer a filled red slab, and no entrance duration or curve changed from `--t-fast` / `--t-base` / `--ease` except the toast, which stays on Sonner's 400ms ease.
