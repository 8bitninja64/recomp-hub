# Recomp Hub design system

How Recomp Hub's interface is built: tokens, components, focus, feedback and themes. The source
of truth is the code: [`apps/recomp-hub/ui/theme.slint`](../apps/recomp-hub/ui/theme.slint)
(tokens), [`components.slint`](../apps/recomp-hub/ui/components.slint) (shared components),
[`app.slint`](../apps/recomp-hub/ui/app.slint) (screens and screen-level parts) and
[`src/ui_logic.rs`](../apps/recomp-hub/src/ui_logic.rs) (palette, layout rules, keyboard, focus
memory, tested in Rust). If this page and the code disagree, the code wins; fix this page.

Goals: a console-like, calm interface that is fully usable with a controller from a couch, a
Steam Deck in the hand, or a keyboard and mouse at a desk; readable at every size; honest about
state.

## Tokens (`Theme` global)

### Colors

Set from Rust (`ui_logic::palette`, `high_contrast_palette`); the values in `theme.slint` are
the default palette, and a unit test keeps them equal.

| Token | Default | High contrast | Used for |
| --- | --- | --- | --- |
| `bg` | `#0E131B` | `#000000` | window background, scroll boxes (tinted) |
| `surface` | `#1C2128` | `#0A0A0A` | cards, buttons at rest |
| `surface-2` | `#292E36` | `#222222` | focused/hovered buttons, toasts, progress track |
| `primary` | `#2B3A55` | `#000000` | backdrop gradient |
| `accent` | `#7FB2FF` | `#FFD60A` | primary button, values on buttons, progress, glow |
| `on-accent` | `#10141C` | `#000000` | text on the accent |
| `text` | `#F3F5F8` | `#FFFFFF` | text |
| `muted` | `#AEB1B6` | `#E6E6E6` | secondary text, hints |
| `ok` / `warn` / `danger` | `#5BD49A` / `#F2C14E` / `#FF8A80` | `#6EF0A0` / `#FFD60A` / `#FF8C82` | status dots, pills, notes |
| `focus` | `#FFFFFF` | `#FFD60A` | the focus ring |
| `focus-surface` | `#373E49` | derived | a focused button |
| `accent-focus` | `#8EC7FF` | derived | a focused primary button |
| `selected` | `#31435E` | derived | the file browser's selected row |

The last three are derived from the others in Rust (`ui_logic`, every palette): a lighter
surface, a lighter accent and the accent at 28% over the list, each moved back until the text
drawn on it stays readable.

### Type

| Token | Size at 100% | Used for |
| --- | --- | --- |
| `display` | 54u | game name on Home (no logo, wide layout) |
| `title` | 32u | screen headings (`Heading`) |
| `heading` | 24u | section titles (`SectionTitle`), file browser title |
| `body` | 18u | default text and button labels |
| `small` | 15u | hints, notes, prompt bar, pills; the smallest text anywhere |

Weights: 800-900 for headings and the primary button, 600-700 for labels and values, 400 for
body text. Text wraps (`word-wrap`) instead of being cut; only single-line paths, the game name
in the top bar and the prompt bar footer elide.

### Size and spacing

- `u` is one logical pixel times the effective interface size. **Every size is a multiple of
  `u`**, so the interface size scales everything together.
- `chosen-scale`: Automatic = window height / 800 in steps of 0.05, between 1.0 and 2.0; or the
  player's percentage (75-200%).
- `fit`: the largest size at which the layouts still fit (designed for 1180x780 logical pixels,
  compact 640x600), never below 0.6. `effective-scale = min(chosen-scale, fit)`; `limited` is
  true when the window capped the size (Settings shows "fitted to window"). Below 0.6 pages
  scroll.
- Page margin `margin`: 64u (compact 24u); `side` centers content at most 1600u wide.
- Common spacing: 10-18u between controls, 28-40u between columns, card padding 40u (compact
  24u). Corner radii: buttons 16u, cards 24u, boxes 14u, pills fully rounded;
  all times `Theme.round` (1, or almost 0 when the game's menus are square).
- Minimum window size 640x400.

### Breakpoints

Computed in `theme.slint` and mirrored in `ui_logic` (the UI harness checks they agree):

- **Wide**: the layouts as designed.
- **Compact**: width below 1100 logical pixels at the chosen size, or portrait. Two-column
  screens become one column (Home's menu column is at most 600u wide, setup's step list becomes a "Step 2
  of 6" line, Diagnostics puts the checks above the buttons). Nothing is hidden.
- **Ultrawide**: aspect ratio above 2.1. Content stays centered at most 1600u wide; the backdrop
  art fills the window.

### Motion

- `anim` 160 ms and `anim-slow` 320 ms, both 0 under reduced motion. Every animation uses these
  tokens, so Settings > Reduced motion turns all of them off.
- Screen change: the new screen fades in with an 8u upward slide (`anim`, ease-out); the old one
  is not animated out.
- Focused button: background, border, glow and a 1.02 scale animate (the scale only when motion
  is on).
- Toasts slide 24u up and fade in; they fade out when their time is up.
- Progress bars animate their width. An indeterminate bar moves only when motion is on; with
  reduced motion it is a still, striped bar with the word "Working".
- No looping decoration, no parallax, nothing that flashes.

## Components

### HubButton (`components.slint`)

The one focusable control. Variants by property:

- `primary`: accent fill, `on-accent` text (Play, Next, Save, the main action of a screen).
- `value`: a value on the right in the accent color (settings rows: "On", "100%"). Values wrap
  at most 240u wide.
- `hint`: a second line in `small`/`muted` (what the row does).
- `show-check` + `selected`: a radio mark (choice lists).
- `toggle` (-1, 0, 1): an on/off row; screen readers hear checked/unchecked.
- `enabled: false`: 55% opacity, not focusable.
- `restore-key`: names the button for focus restoration; `autofocus`: takes focus when its
  screen opens.
- `menu`: an entry of the launcher's menu: no box at rest; in focus a plate, a bar with a fading
  fill, or an underline (`Theme.selection`), in capitals with `Theme.capitals`.
- `grid-nav`, `want-focus`: on-screen keyboard keys (arrows move in a grid, Rust moves focus).

States: rest (surface, 1u faint border), hover (surface-2), focus (`focus-surface`, or
`accent-focus` for a primary button; 3u `focus` border, accent glow, 1.02 scale). Minimum 56u high, 120u wide. Enter, Space and the
controller's confirm press it; Esc and Backspace go back; arrows move focus.

### Layout and containers

- `Card`: the surface panel with 24u radius and a soft shadow. Most screens are one card, or a
  side column plus a card.
- `ScrollPage`: a page that scrolls when its content is taller than the window and **follows the
  focused control** (Slint's Flickable does not), with a thin scroll indicator.
- `ScrollBox`: a focusable box for long text (release notes, the report, check lists, licenses).
  Directions scroll it; at either end the focus moves on, so it never traps the player. Page
  Up/Down, Home and End work. Screen readers see a region with its label.
- `Heading` (title, 800), `SectionTitle` (heading, 800), `Body` (body, muted), `NoteText` (small,
  colored by level: muted, warn, danger, ok).

### Status and progress

- `StatusPill`: Home's status chip. A dot and text tinted by kind: ready (ok), attention (warn),
  problem (danger), busy (accent). Polite live region.
- `CheckLine`: one installation check: a colored dot, label and detail. The level ("OK",
  "Warning", "Problem") is part of the screen-reader label, so color is never the only signal.
- `ProgressBar`: value 0..1 or indeterminate (below 0); role progress indicator with a
  percentage or "Working".

### Prompt bar and glyphs

`PromptBar` sits at the bottom of every screen: the confirm glyph + "Select", the back glyph +
"Back", and a footer on the right (version). `Glyph` draws the face-button symbol for the active
style: a key cap with its name for the keyboard ("Enter", "Esc"), a disc with a letter for Xbox
(A, B) and Nintendo (A, B), a disc with a drawn cross or ring for PlayStation. Glyphs are drawn
shapes, never copied console artwork. The style follows the connected controller (keyboard when
none is connected).

### Lists

- `Choices`: a vertical list of `HubButton`s with radio marks (presets, choice rows, language).
- The file browser list: one focus scope for the whole list with a highlighted row, so long
  folders stay fast (Rust sends only the visible rows). Rows have the list-item role with their
  label and detail.
- Mods and settings pages are lists of rows (`ModRow`, `PageRow`) built in Rust: buttons,
  headings, texts and notes.

## Feedback and dialogs

- **Toasts**: short messages ("Settings applied", "Saved ..."), centered above the prompt bar,
  polite live region. Results that matter stay on the screen as well (notes, status).
- **Two-press confirmation**: destructive repairs and "Return to the previous version" change their
  label to "Press again to confirm" on the first press (`armed`); the second press runs it.
- **Confirm step** (screen 14): a full screen with a title, the list of what will change, the
  action and **Cancel**, which has the focus: confirming takes a deliberate move. Used by "Reset
  to defaults". The Mods screen shows its confirmations (Remove, Keep this one, Delete for good,
  Replace) inside its card the same way, with Cancel focused.
- **Open-a-link step** (screen 16): the full address, "Open in your browser", and Back (focused).
  Used for the support link.
- **Busy states**: a running step shows progress and, where it can stop safely, Cancel; buttons
  that would conflict are disabled, not hidden.
- Nothing shows success until it was checked on disk (the rule of the whole project).

## Focus

- Directions from the controller and the arrow keys become Tab / Shift+Tab, so keyboard and
  controller follow Slint's one focus chain: down/right = next, up/left = previous, in reading
  order. Exceptions: the file browser list and the on-screen keyboard move within themselves.
- Every screen has an autofocus button (usually its main action; Cancel on confirm steps; Back
  while something runs).
- **Focus restoration**: leaving a screen remembers the pressed button's `restore-key`
  (`FocusMemory`); coming back focuses it. Closing a dialog focuses what opened it. After a list
  item is removed the next item, else the previous, else the first control takes the focus.
- The focus ring is always visible (3u, `focus` color, at least 3:1 against every panel).

## Themes and how a game themes itself

A game's manifest may set `[theme] primary`, `accent`, `background` and artwork (`background`,
`logo`, `icon`). `ui_logic::palette` builds the palette from them and **corrects** it rather
than refusing the manifest:

1. The text color is light or dark, whichever contrasts more with the background; a middle-grey
   background is moved away from the text color until text reaches 4.5:1 on every surface.
2. `surface` and `surface-2` are the background mixed 6% and 12% towards the text color.
3. Muted, accent, ok, warn and danger are moved towards the text color until each reaches 4.5:1
   on bg, surface and surface-2 (the accent is used for text values, so it needs 4.5:1, not
   only 3:1).
4. `on-accent` is dark or white, whichever reads better on the accent.

The backdrop is the game's background art (cover-fit) under a scrim, or a gradient from
`primary` to `bg` with a soft accent glow. Home's text (title, subtitle, status, buttons) stays
in a left column 460u wide (600u in compact windows), with the logo at the top; the menu scrolls in
it. Over game art, Home's scrim is a left-to-right gradient that is
nearly opaque behind that column (about the left 60% of a wide window, the whole window in one
column) and lets the art show on the right; a band behind the prompt bar does the same at the
bottom. Muted text there reaches 4.5:1 even over white art (UI harness test
`home_text_is_readable_over_bright_art`, every snapshot size). Without art Home keeps the
lighter gradient.

**High contrast** replaces the palette with the high-contrast column above, hides the
background art and uses a plain gradient.

## Contrast rules (tested)

Checked by unit tests in `ui_logic` for the default palette, the high-contrast palette and
hostile manifest colors:

- `text` on every surface, including the status pill tints: at least 4.5:1.
- `muted`, `accent`, `ok`, `warn`, `danger` on bg, surface and surface-2: at least 4.5:1.
- `on-accent` on the accent: 4.5:1. Glyph letters (bg on text): 4.5:1.
- Text, accent and muted on a focused button (`focus-surface`), `on-accent` on a focused primary
  button (`accent-focus`), text and muted on the selected list row (`selected`): 4.5:1.
- The focus ring on every panel and the accent on the background: at least 3:1.

## Accessibility semantics

- Every interactive element has a role and a label (button, checkbox state, list item, region,
  text input, progress indicator), checked for all 25 screen states by the UI harness.
- Decorative images and dots have role none. The prompt bar's action words ("Select", "Back")
  are text; the glyph key caps beside them are role none, so a screen reader reads only the
  action word.
- Never set `accessible-role: none` on a component's **root**: in Slint 1.19 every use of the
  component inherits it and becomes an unnamed element ("Custom" in UI Automation). Put it on
  the inner elements instead; `slint_text_check::no_component_root_sets_role_none` fails
  otherwise.
- Texts that can be empty are created only when they have text; the harness fails on a text
  element with an empty name.
- Status pills, toasts and live notes are polite live regions.
- Text is never below 15u at 100%.

## Adding a screen

1. Build it from these components; sizes in `u`, colors from `Theme`, timings from `anim`.
2. Every visible string in `@tr("...")` (the `slint_text_check` test fails otherwise).
3. One autofocus button; `restore-key` on buttons that open other screens.
4. Check compact (800x600) and the pseudo-locale: add the state to `SHOTS` in
   `src/ui_harness.rs` and look at the snapshots (see [DEVELOPMENT.md](DEVELOPMENT.md)).
