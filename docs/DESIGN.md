# Zeshicast Design Brief

Design a native Linux keyboard launcher and command center built with Rust and
GTK. It is inspired by Raycast v2 and Vicinae, but should feel Linux-native,
local-first, dense, calm, and keyboard-driven.

The first screen is always root search. Do not make a landing page.

## Mood

Quiet Linux cockpit, with air. One calm surface, no frames inside the window.
Precise typography. One warm accent. Useful live status. No decorative
background.

Direction C ("Вместе", chosen 2026-12-20 on the Design canvas
https://claude.ai/artifact/TQCrXULKudKrwxRUB3w4qL): the simplicity of a single
surface with hairlines (A) plus the pleasant parts of a layered look (B):
32px icon tiles, two-line rows, one amber accent, filled dashboard cards.

## Core Shell

```text
+----------------------------------------------------------+
| Search apps, commands, files, snippets, AI...            | 60
+----------------------------------------------------------+
| Favourites                                               | 28
| [icon] Firefox              browser app          [App]   | 52
| [icon] AI Chat              local model          [Core]  | 52
| [icon] Lock Screen          loginctl             [Sys]   | 52
|                                                          |
| Command Center                                           |
| [icon] Dashboard            system overview      [Core]  |
| [icon] Network              Wi-Fi / VPN / DNS    [Core]  |
+----------------------------------------------------------+
| 14:32 Sun 20 Dec  Ethernet  62%  ▶ Song   Open [↵] Actions [Ctrl+K] | 48
+----------------------------------------------------------+
```

The footer is one 48px bar (`.footer`): the status strip on the left, on the
right the root's Open (Enter, the amber keycap) and Actions (Ctrl+K) buttons
(`.footer-action`), or in a sub-view label + keycap pairs generated from the
shortcut table (`src/ui/shortcuts.rs`), the Enter one amber. In a sub-view the
status keeps only the clock so the hints always fit. "8 of 24" sits at the end
of the search bar.

## Tokens

Direction C gives the launcher its own colours instead of the GTK theme's, so
it looks the same on any desktop; `ui_theme` (system / dark / light) still
picks the theme. Everything is defined once at the top of
`resources/style.css`, with per-theme values filled in by `src/ui/style.rs`
(dark / light):

```text
window_bg_color  #1B1B1E / #F7F7F8                      the one window surface
window_fg_color  #ECECEE / #1C1C1F                      primary text
accent_color     #F5A524 / #D98200                      the amber fill
accent_text      #F5A524 / #8A4F00                      the accent as text
surface_fill     alpha(@window_fg_color, 0.045 / 0.055) the one fill step
fg_secondary     alpha(@window_fg_color, 0.68 / 0.80)   secondary text
fg_tertiary      alpha(@window_fg_color, 0.56 / 0.72)   labels, captions
row_selected     alpha(@window_fg_color, 0.08 / 0.07)   selected row pill
row_hover        alpha(@window_fg_color, 0.045)         hovered row fill
shadow           alpha(black, 0.45 / 0.18)              floating cards (OSD)
on_accent        #1C1404                                text on an amber fill
ac_amber         #F5A623 / #A14A08                      warning, in progress
ac_green         #4BD98A / #137537                      success
ac_red           #FF867B / #C81E1E                      danger, critical
```
`scripts/contrast-check.py` measures every text token (and the component
pairs below) against the base, selected and card surfaces in both themes and
fails under 4.5:1 (3:1 for non-text parts such as the slider thumb).

### Rules

- **Surfaces.** The window plus at most one fill step (`@surface_fill`) for
  cards, tiles, controls and the clipboard preview. No nested cards, and no
  borders or separators inside the window except two hairlines: under the
  search bar and above the footer.
- **Data is neutral.** The amber accent means the primary action (the Enter
  keycap, Play when a player is ready, Send), the focused dashboard card (its
  label, bar and graph) and an active state (connected, enabled switch).
  Levels (sliders, bars), counts, kinds and instructions are neutral.
- **Selection.** One recipe for every list (results, actions, clipboard,
  snippets, notifications, preferences sidebar): a soft `@row_selected` pill,
  radius 10, inset 8px from the window edge. No leading stripe. A critical
  notification is a red trailing `dialog-warning-symbolic`, a connected
  network the accent status text and a trailing check, a critical OSD card a
  red 1px border.
- **Floating card.** Actions (Ctrl+K) is the one view that floats: a card
  (`.action-popover`, one step above the window, radius 12, a soft shadow)
  bottom right over the results, which stay visible. `LauncherView::floats`
  marks it; the navigation stack shows it in an overlay. Esc, Ctrl+K or a
  click outside closes it.
- **Switches** for on/off state (Do not disturb, preferences), never a
  toggle button plus a status chip.
- **Keys.** One keycap style (`.keycap`, a borderless plain label in the body
  face with tabular numerals) for `Ctrl+K`, footer hints, action shortcuts and
  window-grid keys. The primary action's key adds `.primary`: amber.
- **No dot-joined meta strings.** Use layout instead: grid columns, a
  subtitle plus a right-aligned value, keycap + label pairs.
- **Empty states.** `empty_state(icon, title, hint)` (`src/ui/empty_state.rs`);
  controls with no target are hidden or insensitive, never live-looking.
- **Header.** A sub-view's header is the back chip; its count or state goes
  right-aligned via `crate::ui::set_header_status(view, text)`, never as a
  second title under the chip.
- **Motion.** The row entrance plays on the first render after the palette is
  shown, not per keystroke; no hover lift; CSS animations and the OSD level
  glide follow `gtk-enable-animations`.

Typography (`Outfit, Inter, Noto Sans, sans-serif`, set once on `window` and
inherited; monospace only for identifiers, paths and typed values, named in
one rule):

- Scale 11 / 13 / 15 / 17 px at the default 15px body: captions 11, section
  headers 12, secondary text, footer and controls 13, row titles 15, search
  17. Display sizes: dashboard clock 72 (weight 300), metric figures 26 / 52,
  OSD layout code 52.
- Floor 11px. Section headers are 12px/500 sentence case, no tracking.
- Weight 500 for titles and labels, 400 for body. Figures use tabular numerals.
- The `ui_font_size` preference shifts the scale (secondary = body - 2, search
  = body + 2).

Geometry:

- Window: 900x760 (`calculate_launcher_geometry` in `src/ui/launcher/build.rs`)
- Edge: one 20px left content edge (`EDGE` in `src/ui/widgets.rs`) for the
  search text, the footer and blocks that are not rows. Rows are inset 8px
  (CSS margin) and their layout carries a 12px `GUTTER`, so row content lands
  on the same 20px edge.
- Icon slot: 32px (`ICON_SLOT`). App icons and letter avatars fill it;
  symbolic command icons sit at 18px on a 32px `@surface_fill` tile.
- Radius scale: 5 keycap, 8 control and tile, 10 row pill and chip, 12-14
  card, 14-16 window and OSD (the level OSD is a capsule).
- Search header: 64px. Section header: 28px.
- Rows: 44px compact (default), 52px comfortable (`ui_density`); the vertical
  padding follows density, labels carry no min-height.
- Footer: one 48px bar, 1px top hairline (status left, actions or hints right).
- Controls (`.widget-btn`, `dropdown > button`, `.linked > button`): 32px,
  13px/500, neutral surface.
- Preferences sidebar: 190px on the window surface (no panel, no divider),
  14px labels in `@fg_secondary` (primary when selected, on the row pill);
  field labels 14px/500 in the primary colour, rows without dividers.

Dashboard numbers: metric figures are 26px (52px on the large cards) at
weight 500 with tabular numerals, units 13px on the figure's baseline.

## Components

CommandRow:

```text
[Icon 28] [Title][Muted subtitle]              [Accessory]
```

States: normal, hover, selected, disabled, warning, destructive.

SectionHeader:

```text
Favourites
Recent
Command Center
```

FooterHints (sub-views):

```text
[↑ / ↓] Move   [Enter] Open   [Delete] Dismiss   [Esc] Back
```

MetricCard:

```text
+--------------------------+
| Label              Value |
| subtitle                 |
| [progress/sparkline]     |
+--------------------------+
```

ControlCard:

```text
+--------------------------+
| Title                    |
| current state            |
| [icon] [icon] [icon]     |
+--------------------------+
```

Composer:

```text
[context chips]
[input]
[Use Clipboard] [Save] [Ask]
```

## Screens

Root Search:

- Empty query: Favourites, Recent, Command Center.
- Query: ranked results, grouped only when useful.
- No results: fallback suggestions `shell`, `ai`, `file`, `clip`, `translate`.

Action Panel:

- Header with selected action.
- Search actions input.
- Sections: Primary, Manage, Clipboard, Danger.
- Alias/hotkey assignment should become first-class.

Dashboard:

```text
+----------------------------------------------------------+
| 14:32:08                                      Sun, 31 May |
+----------------------------------------------------------+
| [CPU 32% graph] [Memory 61% graph]                       |
| [Disk 48% graph] [Temp 54 C cpu]                         |
| [Network state + controls] [Audio state + controls]      |
| [Media controls]          [Notifications controls]       |
+----------------------------------------------------------+
```

System Monitor:

- Metric cards for load, memory, disk, temp.
- Scrollable process list.
- Per-process memory bars.
- Terminate selected process action.

Network:

- Sections: Interfaces, DNS, Available Wi-Fi, Active VPN.
- Row actions operate only on compatible rows.

AI Chat:

- Header with provider/model chip.
- Scrollable answer area.
- Bottom composer stays visible.
- Use clipboard, copy answer, save snippet.

Settings:

- Future two-pane layout with sections:
  General, Appearance, Features, AI, Integrations, Extensions.

## Renderer Decision (Q2.3, 2026-11-02)

Cairo stays the default GSK renderer. Measured with `scripts/measure.sh --gui`
(see `docs/development.md`): NGL shows the palette no faster (median 33.6 ms
vs 34.4 ms; cold first show 252 vs 203 ms) and keystroke latency is the same,
but the resident memory more than doubles (249 MiB vs 114 MiB), and NGL clips
glyph tops on some drivers. GL remains available as Preferences → Appearance
→ Renderer, and `GSK_RENDERER` overrides both.

## Acceptance Criteria

- Text never clips with Linux fallback fonts.
- Section headers are not selectable.
- Keyboard navigation skips non-action rows.
- Selected/hover states never change row height.
- Every CSS class the code applies has a rule and every rule is used
  (`tests/css_class_coverage.rs`).
- Dashboard cards fit inside 900x760.
- No nested cards.
- No gradient/orb decoration.
- Root search remains the first screen.

## Implementation Order

1. Finish root grouping: Favourites, Recent, Command Center.
2. Footer actions (superseded decision: the compact icon action bar was kept
   in the final design; see the note under Core Shell).
3. Introduce `MetricCard` and `ControlCard` GTK helpers.
4. Rebuild Dashboard on cards.
5. Rebuild Action Panel with sections.
6. Move AI Chat input into bottom composer.
7. Redesign Settings into searchable/two-pane view.
