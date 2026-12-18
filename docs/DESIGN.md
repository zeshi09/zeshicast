# Zeshicast Design Brief

Design a native Linux keyboard launcher and command center built with Rust and
GTK. It is inspired by Raycast v2 and Vicinae, but should feel Linux-native,
local-first, dense, calm, and keyboard-driven.

The first screen is always root search. Do not make a landing page.

## Mood

Quiet Linux cockpit. Dark native command surface. Dense rows. Precise
typography. Subtle separators. Useful live status. No decorative background.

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
| [⊟] [◈] [⎘] [↵]        Actions ⌃K                        | 38
+----------------------------------------------------------+
| 14:32:08  Wi-Fi up  Battery 82%  Vol 48%                 |
+----------------------------------------------------------+
```

Note: the footer shipped as a compact icon action bar (`.action-bar`, 38px
min-height): icon buttons for Show in Files / Pin / Copy / Run expose their
shortcuts via tooltips, and only the `Actions` button carries a text label
(the `Ctrl+K` keycap sits in the search bar). The icons and the counter sit in
fixed `CenterBox` slots, so `Actions` never moves when the counter hides. In a
sub-view the same 38px strip (`.view-hints`) shows keycap + label pairs
generated from the shortcut table (`src/ui/shortcuts.rs`). The status strip is
padding-based (no fixed height).

## Tokens

Base colour roles come from the active GTK theme (`@window_bg_color`,
`@window_fg_color`, `@accent_color`), so the launcher follows the user's
system theme and system accent. Everything else is defined once at the top of
`resources/style.css`, with per-theme values filled in by `src/ui/style.rs`
(dark / light):

```text
fg_secondary   alpha(@window_fg_color, 0.68 / 0.80)   secondary text
fg_tertiary    alpha(@window_fg_color, 0.56 / 0.72)   labels, captions
row_selected   alpha(@window_fg_color, 0.12 / 0.10)   selected row fill
row_hover      alpha(@window_fg_color, 0.045)         hovered row fill
shadow         alpha(black, 0.45 / 0.18)              floating cards (OSD)
on_accent      #101014 / #FFFFFF                      text on an accent fill
ac_amber       #F5A623 / #A14A08                      warning, in progress
ac_green       #4BD98A / #137537                      success
ac_red         #FF867B / #C81E1E                      danger, critical
```

There is no purple brand colour: the accent is the system `@accent_color`.
`scripts/contrast-check.py` measures every text token (and the component
pairs below) against the base, selected and card surfaces in both themes and
fails under 4.5:1 (3:1 for non-text parts such as the slider thumb).

### Rules

- **Data is neutral.** The accent means one of three things: the selection,
  the primary action (Run, Send, Play when a player is ready) and an active
  state (connected, enabled). Counts, kinds, badges and instructions are
  neutral (`@fg_secondary` / `@fg_tertiary`).
- **Selection.** One recipe for every list (results, actions, clipboard,
  snippets, notifications, preferences sidebar): the `@row_selected` fill
  plus a 3px leading stripe in `@accent_color`. The leading edge means
  "selected" and nothing else: a critical notification is a red trailing
  `dialog-warning-symbolic`, a connected network the accent status text and a
  trailing check, a critical OSD card a red 1px border.
- **Keys.** One keycap style (`.keycap`, a plain label in the body face with
  tabular numerals, no brackets) for `Ctrl+K`, footer hints, action shortcuts
  and window-grid keys.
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

- Scale 11 / 13 / 15 / 17 px at the default 15px body: captions and section
  headers 11, secondary text and controls 13, row titles 15, search 17.
  Display sizes: dashboard clock 64, metric figures 26 / 52, OSD layout code 52.
- Floor 11px. Section headers are 11px/500 sentence case, no tracking.
- Weight 500 for titles and labels, 400 for body. Figures use tabular numerals.
- The `ui_font_size` preference shifts the scale (secondary = body - 2, search
  = body + 2).

Geometry:

- Window: 900x760 (`calculate_launcher_geometry` in `src/ui/launcher/build.rs`)
- Gutter: one 14px left/right content edge (`GUTTER` in `src/ui/widgets.rs`).
  Row layouts carry it as their margin (rows have no horizontal CSS padding);
  chrome (search bar, hints, footers, status strip) as CSS padding.
- Icon slot: 28px (`ICON_SLOT`). App icons and letter avatars fill it;
  symbolic command icons sit bare in it at 18px in `@fg_secondary`.
- Radius scale: 5 chip and keycap, 8 control and tile, 10 card, 14-16 window
  and OSD (the level OSD is a capsule).
- Search header: 60px. Section header: 28px.
- Rows: 44px compact (default), 52px comfortable (`ui_density`); the vertical
  padding follows density, labels carry no min-height.
- Footer (action bar and sub-view hints): 38px min-height, 1px top border.
- Controls (`.widget-btn`, `dropdown > button`, `.linked > button`): 32px,
  13px/500, neutral surface.
- Preferences sidebar: 170px, 13px labels in `@fg_secondary` (primary when
  selected); field labels 13px in the primary colour.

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
