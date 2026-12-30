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
32px icon tiles, two-line rows, one accent, filled dashboard cards. The
mockups draw the accent amber; the launcher takes it from the GTK theme.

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
| 14:32 Sun 20 Dec  Ethernet  62%  ▶ Song      Actions [Ctrl] [K] | 48
+----------------------------------------------------------+
```

The footer is one 48px bar (`.footer`): the status strip on the left, on the
right the root's Actions (Ctrl+K) button (`.footer-action`), or in a sub-view
label + keycap pairs generated from the shortcut table (`src/ui/shortcuts.rs`).
The view's main action (Enter, or Play / pause and Snap window where it is not
on Enter) is the one accent keycap; of alternatives ("hjkl, arrows") only the
first is. In a sub-view the status keeps the clock and one chip, never the
view's own: the volume under Media and Network, the track under Audio, the
connection elsewhere, so the hints always fit. A view that counts or targets
something says so instead of the chip (`set_footer_context`: "3 entries",
"503 processes", "Workspace 1"). Plain lists (Clipboard, Notifications) do not
offer "Move ↑ ↓". The search bar ends with the result count ("33
results"); typing groups the results (Applications, Commands, Windows, …) in
the order of their best match, and the selected row shows what Enter does ("Open ↵",
"Run ↵", "Paste ↵") instead of its kind.

## Words

One word per thing, wherever it is named. The verb of a row is the same in the
row, the first row of Actions and its footer (`src/action/verb.rs`); a
confirmation is more exact ("Run" on the "Power off" row, then "Power off").

| Thing | Word | Not |
| --- | --- | --- |
| The settings view | Preferences (General, Appearance, Keyboard, Features, AI, Privacy, About) | Settings |
| One item of the clipboard history | clipboard entry | item |
| Ending a process (SIGTERM) | Terminate | Kill |
| Enter on an application, file, link, view or window | Open | Run |
| Enter on a command or script | Run | Open |
| Enter on a value | Copy, or Paste when it pastes | |

A confirmation asks about the action and its object ("Power off?"), its button
repeats the verb, its body says what is lost. A shell command keeps the generic
"Run shell command?": its title may come from a manifest. A single delete asks
first while Ctrl+Z cannot bring back all of it. A success toast gets its "✓" in
`show_toast_for`, never in the message. The key lists of `--help` and the
README come from the shortcut table.

## Tokens

The colours come from the GTK theme, including the user's `gtk.css` (Stylix
writes one), so the launcher matches the desktop; `ui_theme` (system / dark /
light) still picks light or dark. `src/ui/style.rs` reads the theme's window
pair and accent (GTK's own theme names them differently from libadwaita, both
are known) and computes the tokens at the top of `resources/style.css` from
them. Whether the window is dark is read from its colours, never from the
setting. A theme promises no contrast for its accent as text or for ours on its
surfaces, so each value below is a starting point that
`src/ui/theme_colors.rs` moves just far enough to reach 4.5:1 (dark / light):

```text
window_bg        theme                                   the one window surface
window_fg        theme                                   primary text
accent_fill      theme accent_bg_color                   the accent fill
on_accent        theme accent_fg_color                   text on an accent fill
accent_text      theme accent_color                      the accent as text, lines
accent_on_tint   accent_text                             the same on @accent_tint
red_on_tint      ac_red                                  red text on its own tint
surface_fill     alpha(@window_fg, 0.045 / 0.055)        the one fill step
fg_secondary     alpha(@window_fg, 0.68 / 0.80)          secondary text
fg_tertiary      alpha(@window_fg, 0.60 / 0.72)          labels, captions
row_selected     alpha(@window_fg, 0.08 / 0.07)          selected row pill
row_hover        alpha(@window_fg, 0.045)                hovered row fill
shadow           alpha(black, 0.45 / 0.18)               floating cards (OSD)
ac_amber         #F5A623 / #A14A08                       warning, in progress
ac_green         #4BD98A / #137537                       success
ac_red           #FF867B / #C81E1E                       danger, critical
```
`scripts/contrast-check.py --shots <visual-check output>` measures every text
token (and the component pairs) against the base, selected and card surfaces in
both themes, and the painted pairs (Terminate, the window grid caption, the
focused card's label) as they are on the screenshots. It fails under 4.5:1 (3:1
for non-text parts such as the slider thumb) and when a pair is not found.

### Rules

- **Surfaces.** The window plus at most one fill step (`@surface_fill`) for
  cards, tiles, controls and the clipboard preview. No nested cards, and no
  borders or separators inside the window except two hairlines: under the
  search bar and above the footer.
- **Data is neutral.** The accent means the primary action (the Enter
  keycap, Play when a player is ready, Send), the focused dashboard card (its
  label, bar and graph) and an active state (connected, enabled switch).
  Levels (sliders, bars), counts, kinds and instructions are neutral.
- **Selection.** One recipe for every list (results, actions, clipboard,
  snippets, notifications, preferences sidebar): a soft `@row_selected` pill,
  radius 10, inset 8px from the window edge. No leading stripe. A critical
  notification is a red letter tile and a red "Critical, 1 h ago"; the
  default audio device and a connected network carry a drawn accent check
  (`check_glyph`); a critical OSD card a red 1px border. A Wi-Fi network's
  tile draws only the arcs its signal reaches (`wifi_tile`): theme icons
  draw the unlit ones too.
- **Floating card.** Actions (Ctrl+K) is the one view that floats: a card
  (`.action-popover`, one step above the window, radius 12, a soft shadow)
  bottom right over the results, which stay visible. `LauncherView::floats`
  marks it; the navigation stack shows it in an overlay. Esc, Ctrl+K or a
  click outside closes it.
- **Switches** for on/off state (Do not disturb, preferences), never a
  toggle button plus a status chip.
- **Keys.** One keycap style (`.keycap`) for footer hints, action shortcuts
  and window-grid keys, one cap per key: `keycaps("Ctrl+K")` draws "Ctrl"
  "K", Enter is "↵". The main action's caps add `.primary` (the accent fill).
- **No dot-joined meta strings.** Use layout instead: grid columns, a
  subtitle plus a right-aligned value, keycap + label pairs.
- **Empty states.** `empty_state(icon, title, hint)` (`src/ui/empty_state.rs`);
  controls with no target are hidden or insensitive, never live-looking.
- **Header.** A sub-view's header (56px, no hairline) is the way back: a
  chevron and the view's name. Its count or state goes right-aligned via
  `crate::ui::set_header_status(view, text)`, never as a second title under
  it; its controls (Notifications' Do not disturb and Clear all, Clipboard's
  kind filter) sit after the status, from the view's `header_tools`.
- **Motion.** The palette, its rows and the Actions card appear at once: they
  are opened too often to animate. No hover lift; the remaining CSS animations
  and the OSD level glide follow `gtk-enable-animations`.

Typography (`Outfit, Inter, Noto Sans, sans-serif`, set once on `window` and
inherited; monospace only for identifiers, paths and typed values, named in
one rule):

- Roles, at the default 15px body: caption 11 (keycaps, notes), label 12
  (section headers, badges, table cells), secondary 13 (subtitles, footer,
  controls), body 15 (row titles, view names, settings), search 20. Fixed
  display sizes: dashboard clock 72 (weight 300), metric figures 26 / 52, OSD
  layout code 52.
- Floor 11px. Section headers are weight 500, sentence case, no tracking.
- Weight 500 for titles and labels, 400 for body. Figures use tabular numerals.
- The `ui_font_size` preference moves every role together (`Metrics` in
  `src/ui/style.rs`); text in the stylesheet has no size of its own.

Geometry:

- Window: 900x760 (`calculate_launcher_geometry` in `src/ui/launcher/build.rs`)
- Edge: one 20px content edge on the left and on the right (`EDGE` in
  `src/ui/widgets.rs`) for the search text, the footer, headers and blocks
  that are not rows. Rows are inset 8px (CSS margin) and their layout carries
  a 12px `GUTTER`, so row content lands on the same edges. A button whose
  text or glyph sits on an edge (the chevron, the root's Actions) lets its
  hover fill reach past it. The Actions card has its own 18px edge.
- Icon slot: 32px (`ICON_SLOT`). App icons and letter avatars fill it;
  symbolic command icons sit at 18px on a 32px `@surface_fill` tile.
- Radius scale: 5 keycap, 8 control and tile, 10 row pill and chip, 12-14
  card, 14-16 window and OSD (the level OSD is a capsule).
- Search header: 64px with a drawn magnifier, query 20px; a sub-view's
  header 56px. Section header: 28px.
- Rows: 52px comfortable (default), 44px compact (`ui_density`); the vertical
  padding follows density, labels carry no min-height. Rows are built with
  `row_layout` and add no vertical margins of their own. The Actions card's
  rows stay 40px; a notification takes up to four lines (meta, summary, two
  of body, the rest in the tooltip) with the row padding tripled. Font
  specimens grow with their face.
- Sliders: a 4px trough and a 14px thumb.
- Footer: one 48px bar, 1px top hairline (status left, actions or hints right).
- Controls (`.widget-btn`, `dropdown > button`, `.linked > button`): 32px,
  13px/500, neutral surface.
- Preferences sidebar: 216px on the window surface (no panel, no divider),
  body-size labels in `@fg_secondary` (primary when selected, on the row pill);
  field labels 500 in the primary colour, rows without dividers. Text
  fields are one 380px width; numbers are a "− 1000 +" stepper
  (`.pref-stepper`) on one surface.

Dashboard numbers: metric figures are 26px (52px on the large cards) at
weight 500 with tabular numerals, units 13px on the figure's baseline. The
figure sits right under the card's heading, so a row of cards has one
baseline.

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
Open [↵]   Dismiss [Del]   Back [Esc]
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

- Every metric is a card, on one four-column grid: CPU, Memory, Disk, Network;
  under them Pressure, GPU and Disk I/O (two columns, a row per disk). No
  bare text rows between the cards and the process list.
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

Preferences:

- Two panes, a search and the sections General, Appearance, Keyboard,
  Features, AI, Privacy, About.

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
7. Redesign Preferences into searchable/two-pane view.
