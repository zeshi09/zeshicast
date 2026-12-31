# Changelog

All notable user-facing changes. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versions follow [SemVer](https://semver.org/) (0.x: anything may change).

Every commit that changes behaviour adds a line under **Unreleased**
(`docs/product-plan-2026-11-02.md`, Definition of Done #4). A release moves
the section under a version heading and tags it `vX.Y.Z`.

## [Unreleased]

### Fixed

- The scroll bar was a wide block that ran under the selected row with some GTK
  themes: it is a thin line beside the rows now, a little thicker under the
  pointer.

## [0.8.0] — 2026-12-31

Back up `~/.config/zeshicast` before upgrading: the database format changes and
0.7.2 cannot open it afterwards. GTK 4.14 or newer is required.

### Added

- Screen readers: the selected result and the number of results, opened views,
  toasts, level and layout changes are spoken; settings, form fields, sliders and
  the snippet editor have names.

### Changed

- `--export --include-history` warns when the archive has no key for the
  encrypted history and snippets (the key is in the keyring and
  `--include-secrets` was not given).
- `--extension-lint` warns when a placeholder lands in text that is parsed a
  second time (`sh -c`, `eval`, `ssh`, `awk`, …), and the docs explain where
  placeholder quoting stops protecting you.
- The database schema is 11: an older zeshicast refuses to open the database
  after this version has run.
- The results list no longer waits for a slow extension, compositor or
  Bluetooth service: the other rows are shown after about 30 ms and theirs are
  added when they arrive. Extensions are asked at the same time, and one that
  hangs is skipped for 2 seconds.
- zeshicast is released under the MIT license. The bundled Outfit and JetBrains
  Mono fonts keep theirs (OFL 1.1, next to the font files).
- The user services no longer run `--quit` on stop, retry a failed start less
  and less often (up to 30 s apart), and stay down when a daemon started some
  other way is already running.
- `zeshicast`: a usage mistake (unknown option, missing value, extra argument)
  is reported on stderr with exit code 2 instead of being searched for.
  `--help` and the new `--version` count only as the first argument;
  `zeshicast -- --foo` searches for text that starts with a dash.
- The palette, its rows and the Actions menu appear at once, without an entrance
  animation.
- Text colours are computed from the theme's real colours: an accent too pale to
  read as text, or a dim foreground, is strengthened to 4.5:1. The light or dark
  tones follow the actual window colour, not the scheme setting.
- GTK 4.14 or newer is required.
- One word per action everywhere: Open, Run, Copy, Paste, Terminate (no more
  "Kill"), and "clipboard entry" instead of "item".
- Confirmations name the action and what it acts on, the button repeats the
  verb, and the text says what is lost.
- Preferences has an "AI" section, "Extensions" is now "Features", and AI errors
  point to "Preferences → AI".
- The key list in `zeshicast-gtk --help` and the README comes from the shortcut
  table.
- The font size preference moves all text, not only the rows.
- Audio: Tab walks every control (devices, mute, volume), and Up and Down cross
  between the output and input lists.
- Clipboard: Tab from the history goes to the kind filter.

### Fixed

- The NixOS module replaced the session's `PATH` with five basic packages:
  shell commands, compositor tools and apps started by name were not found.
  The Home Manager module was not affected.
- A clipboard or typed value could run as shell code from more command
  templates: `for((…))` and `if((…))` without a space, `#` in a `[[ … ]]` or
  extglob pattern, `[ -v … ]`, `printf -v`, `read`, `declare`, and `let` after
  an assignment or `command`. The placeholder is left as text there.
- Shell commands, AI questions and texts to translate or search the web for are
  no longer kept in the usage history in plaintext; old rows are deleted.
- The export without history leaves out the plaintext files from before SQLite
  (`clipboard.txt`, `*.migrated`).
- A build without keyring support (the binary on the releases page) says that it
  cannot read the key, instead of calling it lost and suggesting
  `--reset-encrypted-data`.
- The running daemon no longer overwrites preferences, aliases, pins or
  switched-off extensions that were imported or edited by hand: it applies only
  your change on top of the file on disk.
- `preferences.toml` repaired by hand can be written again without restarting
  the daemon, and `--import` says that the daemon needs a restart.
- Error toasts wrap to up to three lines, stay at least 5 seconds and wait
  while the pointer is on them.
- "Hotkey binding copied" no longer appears when the copy failed.
- A notification's actions now work from the history: apps are told it was
  closed only when it leaves the history, not when its popup does. Invoking an
  action ends the notification unless the app marked it `resident`.
- "Clear all" and dismissing a notification can be undone with Ctrl+Z for 5
  seconds.
- The Audio view no longer lists port links as streams.
- Installed and removed applications are picked up when the palette is opened,
  without restarting the daemon.
- Files under a symlinked `~/Downloads`, `~/Documents` or home folder no longer
  disappear from search after a restart, and new files there are noticed.
- Pinning no longer pushes a weak match above an exact or prefix match: with a
  query, a pin only decides between results that match equally well.
- Applications are found by their generic name, keywords and names in the
  daemon's locale ("browser", "text editor").
- Wi-Fi: "Connected" is reported only once NetworkManager has activated the
  connection. A failed attempt no longer leaves a broken profile behind, and a
  rejected password is asked for again.
- Wi-Fi: saved networks are recognised, connected and disconnected by their
  profile even when its name differs from the network name.
- Enter on Cancel in the Wi-Fi password panel cancels instead of connecting.
- Closed dialogs and forms are freed from memory.
- Programs started from the launcher no longer inherit its
  `GSK_RENDERER=cairo` or the variables of the Nix wrapper.
- A script that finishes after you left its output view no longer closes the
  palette: a failure or its output is announced instead.
- Without a daemon the process stays until AI requests, translations, extension
  items, scripts, Wi-Fi and volume changes are finished and reported.
- `--export` accepts the path after its flags, and `--include-secrets no` or `0`
  no longer includes the secrets.
- `zeshicast-gtk --daemon` no longer turns a launcher opened without a daemon
  into one that systemd does not supervise: it exits with 75 and systemd tries
  again, or with 3 when a daemon is already running.
- A volume or brightness key pressed without a daemon could leave an invisible
  process running.
- Running the test suite with the GUI features no longer resizes the focused
  window or pauses the music of whoever runs it.
- With a GTK theme that does not define libadwaita's colour names, GTK's own
  included, the launcher window was transparent.
- "Terminate", the caption in the window grid and the key on the accent fill had
  too little contrast.
- Hint rows ("No Wi-Fi networks found") drew their icon from a font that is not
  shipped: a circle or an empty box.
- Wi-Fi: a new password replaces the one in the saved network instead of adding
  a second profile, and an attempt that times out is cancelled.
- Rows in Snippets, Network and Notifications follow the density setting: at
  least 52px tall, 44px in compact.
- Headers, footer, cards and previews share one 20px edge on both sides, and the
  footer keys no longer jump when Actions opens.
- Figures in the Dashboard and System monitor cards sit on one line, and
  changing numbers no longer shift.
- A long word without spaces (a hash, a token) in the clipboard preview or a
  notification no longer widens the window.
- Notifications in the history show two lines of the text, with all of it in a
  tooltip; many short lines no longer make a screen-tall row.
- The footer no longer says "Copy and close" where the launcher stays open.
- "No results" no longer comes with a result count.
- Privacy shows the real clipboard retention instead of "100".
- Every success message carries the ✓ mark.
- Deleting an image from the clipboard history no longer offers an undo that
  could not bring it back, and an undo that private mode blocks says so.
- Return and Space press the focused button, switch or slider instead of
  running the view's own action.
- An open drop-down (the Clipboard kind filter, choices in a form) gets the
  arrows, Return and Esc before the view or the form does.
- Tab in the root view goes round the search, the results and the Actions
  button again.
- The focus ring follows the selected row, and a focused Network, Audio or Media
  card on the dashboard is visible.
- Ctrl+Z with nothing to undo, and Home and End in a field with text, stay with
  the field.
- Dashboard: Tab returns from the back button to the cards.
- Clipboard: a filter with no matches says so instead of "Nothing copied yet".
- A very long command in a confirmation scrolls instead of pushing the buttons
  off the screen, and a line break in a command's title is shown as a space.
- The first letter typed while a result row or a button has the focus is no
  longer lost.
- Enter or Space right after opening Media no longer goes back.
- Preferences: the arrow keys in the section list change the page.

## [0.7.2] — 2026-12-24

### Changed

- System monitor: pressure, GPU and disk I/O are cards like the other metrics,
  not a text table under them.
- **Extensions:** a command that uses `{{clipboard}}` needs `clipboard_read` in
  its `permissions` and in the manifest; without it the command is shown as
  blocked. `{{pref:name}}` reads only the keys the command declares under
  `[preferences]`, not all of `preferences.toml`. Your own commands are not
  affected.
- The switches in the Extensions view work (they only dimmed the row before): a
  switched-off command, script or binary leaves the search and `--cmd`, and
  stays off after a restart. Space flips the selected row.
- Placeholders inside arithmetic, `"${name:-…}"` and other shell constructs
  where no quoting is safe are left as text. Assign the value first
  (`v={{clipboard}}; echo "${v:-none}"`).
- "Run in terminal" is offered only for real commands, and passes their
  environment.

### Fixed

- A clipboard or typed value could run as shell code from some command
  templates: two here-documents on one line, a partly quoted delimiter, a
  backslash before the placeholder in a here-document, nested quotes in
  `"${…}"`, `case` inside `$(…)`, nested arithmetic.
- A wrong database key could be accepted after a usage write, or an old one kept
  after `--reset-encrypted-data` while the daemon runs, and new history
  rows were then encrypted with it.
- The permission log stores a command's template, not the clipboard text or
  tokens filled into it.
- Importing a small archive that unpacks to a huge one stops at the limit;
  imported and exported files are readable by you only; your history is kept
  when the daemon is running during an import.
- The export without secrets leaves out `env` however it is written in a command
  file, and copies such as `preferences.toml.bad-…` that still hold keys.
- A malformed D-Bus reply (media player, network, Bluetooth, power, keyring)
  no longer crashes the daemon.
- One notification can no longer take unlimited memory with its text, actions
  or icon; a transient one hidden by Do Not Disturb is closed.
- File search watches the remaining folders when one of them (such as Desktop)
  does not exist.
- An alias finds apps, files, snippets and other entries even when the typed
  word does not match their name. `--cmd run` runs exactly the entry it names.
- Theme, font and GPU settings apply when saved, without a restart.
- The selected audio device stays selected while the view updates; Page Up and
  Page Down move by a page instead of jumping to an end.
- `zeshicast --dmenu --password` no longer waits for input on stdin.
- A slow JSON command no longer replaces the results of a newer one, and a
  blocked script is refused instead of being logged as run.

## [0.7.1] — 2026-12-21

### Fixed

- Saving a snippet, saving or removing an alias, Ctrl+Z (undo) and a
  preference that failed to save could crash the palette (a RefCell was
  still borrowed while the list refreshed).
- Paste through wtype (Enter on clipboard and snippets with "Paste") typed
  "-M ctrl v -m ctrl" as text instead of pressing Ctrl+V.
- A value substituted into a here-document could complete the delimiter
  with the text around the placeholder (`E{{clipboard}}` with "OF…") and run
  the rest as commands; such a value is now left unsubstituted.
- A client could not close its own transient notification over D-Bus
  (`CloseNotification` was ignored), and the close signal was sent while
  the notification state was locked.
- Saved Wi-Fi profiles are read from NetworkManager over D-Bus again (the
  call used did not exist, so nmcli was spawned every time).
- A hung media player could freeze the palette for a moment when a media
  key was pressed while the poller was asking it.
- A copied event stream from a worker could close for every sender when one
  copy was dropped.
- A watcher child failing to start after the daemon exited no longer
  allocates between fork and exec.
- The `git-log` example command works: the workspace is a path under your
  home directory and an empty query lists the whole history.
- Notification icons sent as a file path show on NixOS (icon directories
  there are links into /nix/store) and when the home directory is a link.
- Covers whose path has spaces or non-ASCII characters are shown (Media and
  the dashboard); a remote cover that fails to load no longer leaves the
  previous track's cover up.
- Ctrl shortcuts work with Caps Lock on.
- Backspace goes back from a view opened from a search query.
- Snapping a window no longer blocks the palette, and a failed snap says so
  instead of "Applied".
- One click on an audio device activates it once; a webcam is no longer
  taken for the default microphone, nor camera streams for audio streams;
  volume changes update promptly while PipeWire is busy.
- Network speeds in System monitor no longer read 0 for every interface but
  the first; saved Wi-Fi and VPN names with `:` are recognised by the nmcli
  fallback; two Wi-Fi operations no longer clear each other's progress.
- Copying to the clipboard can no longer freeze the palette when `wl-copy`
  or `xclip` hangs on a large text; a text copied again shows its new age.
- After confirming a lower clipboard retention, the field shows the new
  value. A stopped AI answer says "Cancelled". Clicking an emoji category
  keeps the typed search.
- Typing `system` lists the system actions; `CALC 2+2` and `SHELL ls` work in
  any letter case; a JSON command found by name shows its result list.
- The calculator shows large whole numbers (1e20) instead of
  9223372036854775807. `{{uuid}}` is a random version-4 UUID (two in one
  template used to be equal).
- Extension actions that open a `file://` URL need the `filesystem`
  permission, as declared, instead of being refused; a `network`-only
  extension can no longer open local files that way.
- Extension registry and package downloads refuse redirects to plain http.
- An AI or translate endpoint ending in `/` works; a streamed AI reply line
  is capped at 1 MiB.
- Config export fails instead of writing a truncated archive or an empty
  command file; two imports within one second no longer collide.
- Service search no longer hangs on an unresponsive `systemctl --user`; the
  niri layout watcher stops when nothing listens to it any more.
- A symlink loop in an applications directory no longer lists apps several
  times. `RUST_LOG` filters match targets in any case.
- The extension template answers with the request's own JSON-RPC id;
  `scripts/install-user.sh` handles an install path with `&`, `|` or `\`.

## [0.7.0] — 2026-12-21

### Changed

- The launcher takes its colours from the GTK theme again, including your
  `gtk.css` (Stylix writes one): background, text and the accent follow the
  desktop. The amber of 0.6.0 is gone.
- Closer to the "direction C" mockups everywhere:
  - Search: a magnifier before the query; typed results are grouped
    (Applications, Commands, Windows, …); the selected row shows "Open ↵";
    the counter reads "33 results". Rows are 52px by default (the
    comfortable density; compact is still in Preferences). The Open button
    left the footer: Enter and a click open as before.
  - Keys are drawn one cap per key ("Ctrl" "K", "↵").
  - Sub-views: a lower header with a chevron and no line under it. The
    footer keeps the clock and one status item (the volume under Media and
    Network, the track under Audio, the connection elsewhere), or says what
    the view holds: "3 entries" in Clipboard, "503 processes" in System
    monitor, "Workspace 1" in Window grid. Plain lists no longer show a
    "Move ↑ ↓" hint.
  - Dashboard: the clock on the left with the stats beside it, four metric
    cards with CPU and memory graphs, and control cards with an icon tile
    and a second line ("eno1, 10.0.0.24"); the media card shows the track's
    cover.
  - System monitor: four overview cards (CPU, Memory, Disk, Network), a
    compact pressure / IO / GPU table, and a red Terminate on the selected
    process.
  - Notifications: the count, Do not disturb and Clear all are in the
    header; the list is grouped Today / Earlier; times read "5 min ago"; a
    critical one says "Critical, …" in red; app icons from the icon theme.
  - Audio: device rows with an icon, "Default output" / "Available" and an
    accent check; mute buttons are tiles; thinner sliders.
  - Clipboard: the kind filter is in the header, rows say "Text, just now",
    the preview reads "31 characters, just now" and lost its Copy button
    (Enter copies).
  - Window grid: the target region names itself, its key is highlighted, and
    the status is in the header.
  - Network: a Wi-Fi glyph that lights as many arcs as the signal reaches,
    "Connected, 10.0.0.24".
  - Media: the seek buttons are bare glyphs, the play button is larger.
  - Preferences: the section's name heads its page, the search is bare text
    after a magnifier, units go under the setting ("Milliseconds"), text
    fields share one width and the refresh interval is a "− 1000 +" stepper.
  - The dashboard's footer hint reads "Move ← → · Open ↵" (Space still
    activates a card); the window grid's reads "Snap window hjkl arrows".

### Fixed

- The Enter key in the Actions card lost its accent on the selected row.
- Sliders were drawn 8px thick under some themes.
- The Preferences sidebar took half the window instead of its 216px.

## [0.6.0] — 2026-12-20

### Changed

- New look ("direction C"): one dark or light surface with no frames inside
  the window, only a thin line under the search and one above the footer. The
  selected row is a soft rounded highlight instead of a coloured stripe, and
  command icons sit on small tiles.
- The launcher has its own colours now and no longer takes the GTK theme's
  background and accent. The one accent is a warm amber: the Enter key in the
  footer, the focused dashboard card, an enabled switch and the play button.
- One footer instead of two. The status (time, network, volume, media) is on
  the left. On the right are Open (Enter) and Actions (Ctrl+K) in the search,
  or the current view's keys. "8 of 24" moved to the end of the search bar.
- The Show in files, Pin and Copy icon buttons left the footer. Their keys
  (Ctrl+Shift+F, Ctrl+P, Ctrl+Enter) and the Actions panel still do the same.
- In the clipboard view the preview is a panel next to the list, without
  separator lines. The window grid, preferences, dashboard and system monitor
  lost their borders too.
- Actions (Ctrl+K) opens as a card over the results instead of a page of its
  own, so the search stays in view. Esc, Ctrl+K or a click outside closes it.
- The media view puts a large cover, the track and the controls in one
  centred column.
- Do not disturb in the notifications view is a switch.

## [0.5.1] — 2026-12-20

### Fixed

- The Nix package builds again. One worker test could abort the test run
  under load (about 1 in 130 runs), and the package runs the tests while it
  builds. The launcher itself was not affected.

## [0.5.0] — 2026-12-19

### Upgrading

- No database migration: schema 7 stays. SQLite is now 3.54.1 (bundled,
  rusqlite 0.41), and building from source needs Rust 1.89.
- The window grid's "Top-right ¼" key moved from `I` to `O`.
- The battery chip reads "Charging, 25 min to full" instead of joining the
  parts with "·".

### Added

- Notifications keep their actions. Enter on a notification runs its
  default action (`ActionInvoked(id, "default")`), and the server
  advertises the "actions" capability. The Notifications view shows the
  count in its header.
- Footer hints are keycaps generated from the shortcut table. They follow
  the selected row ("Enter Copy IP" on a connected network) and drop keys
  that have nothing to act on (an empty Audio or Media view offers only Esc).
- System monitor names processes from their command line instead of the
  15-character `comm`, adds a PID column and labels the terminate button.
- `scripts/readme-shots.sh` takes the README screenshots in a headless sway
  with staged audio devices, a player, networks and notifications.

### Changed

- One design system across views, after two design reviews (hallmark,
  impeccable):
  - Selection is a 3px leading stripe plus a stronger fill, the same in
    every list. Nothing else uses the leading edge: a critical notification
    has a red tile and a warning icon, and a connected network has a check.
  - One 14px gutter and a 28px icon slot line titles up everywhere. Rows
    are 44 px (compact) and 52 px (comfortable), density works again, and
    the type scale is 11/13/15/17.
  - Keycaps look the same everywhere (Ctrl+K, footer, window grid). The
    window grid is a 5-column grid of keycaps.
  - Audio, Media, AI, Clipboard and Extensions share one empty state.
  - Meta text is laid out in columns instead of joined with "·". The
    action panel uses symbolic icons with shortcuts on the right.
  - Preferences has a 170 px sidebar and quieter stock controls. Only
    code-like settings use the monospace face.
- Contrast follows the theme: muted text, accent text, the slider trough
  and badges on a selected row all meet their targets in both themes
  (`scripts/contrast-check.py`). The "system" theme no longer prints a GTK
  warning.
- Animations respect `gtk-enable-animations`, the OSD level bar included.
  Rows animate in only on the first render after the palette shows.
- The UI thread no longer blocks:
  - the database runs on one worker with a long-lived connection, flushed
    on shutdown;
  - views paint from the poll cache;
  - D-Bus calls are async;
  - image thumbnails decode on a worker.
- Terminal commands are passed as argv. `.desktop` files are parsed per
  the spec, and the file index evicts removed files.
- Without the daemon, the window hides and lingers instead of being rebuilt
  on every call.
- Result rows show real icons, as the design system specifies: an app's own
  icon from its `.desktop` file (the colour in a list is now the app's),
  a command's symbolic icon as a glyph on the neutral tile, and the letter
  tile only when the theme has no icon. Icons are loaded once per name and
  size: loading them per row grew the daemon by megabytes per query. With
  icons, idle RSS is ~20 MiB higher (136–144 vs 110–127 MiB in the nested
  benchmark) and keystroke p95 ~3 ms.
- The focused dashboard card's bar takes the accent, like the selected row;
  the others stay neutral unless they warn.
- Unslop pass (heydamir/unslop): violet is gone. Letter tiles are neutral
  instead of a hue per name, and bars are neutral, turning amber above 65 %
  and red above 85 % (dashboard, monitor, cores, RAM). The monitor's history
  lines use the theme accent, without the glow. Connect buttons and the
  connection chip no longer use the accent, and an empty clipboard's copy
  button is quiet. Labels are sentence case (no uppercase tracking),
  figures use weight 500, small text has no negative tracking, and memory
  is in GiB/MiB everywhere. Placeholders lost their "…" ("Search apps and
  commands"), the AI chat starts with "Answers from the selected Ollama
  model appear here" instead of a greeting, and emoji categories are plain
  words. The action panel's back button says "Actions", and the dashboard
  clock's colon no longer blinks.

### Fixed

- An image whose header declares huge dimensions is refused before it is
  decoded. Before, one such clipboard image could exhaust memory.
- Enter pressed before results arrive runs the right row, and is cancelled
  when the query changes.

### Security

- Dependency advisories cleared: rusqlite 0.41 (RUSTSEC-2026-0459),
  serde_json 1.0.157, url 2.5.9, rustix 1.1.6.

## [0.4.0] — 2026-11-04

### Upgrading

- No database migration: 0.3.0's schema 7 stays.
- To get the volume and brightness OSD, bind the keys to
  `zeshicast-gtk --volume …` / `--brightness …` (README, "Volume and
  brightness keys with an on-screen level").
- Extensions: a search row's `score` is capped at 500.

### Added

- The dashboard shows the power profile next to the battery when
  power-profiles-daemon runs; a click switches to the next one
  (`powerprofilesctl`, through the execution gateway), and a change made
  elsewhere shows at once.
- Volume OSD: `zeshicast-gtk --volume +5|-5|40|mute` and `--mic-mute`
  change the level with `wpctl` and show it at the bottom of the screen with
  a gliding bar; a burst of key presses updates one OSD. Bind the volume
  keys to it (README, "Volume keys"). Shown under Do Not Disturb too.
- Brightness OSD for laptops: `zeshicast-gtk --brightness +10|-10|60`
  changes the backlight through logind (no root, never below 1 %) and shows
  the level; changes from firmware keys or other tools show it too. External
  monitors (DDC/CI) are not supported.
- Volume changes made elsewhere (pavucontrol, a headset, a new default
  device) reach the palette at once through PipeWire events
  (`pw-dump --monitor`) instead of the one-second poll, and show the level
  OSD while the palette is closed. The microphone shows only when its mute
  flips, since calls move its volume on their own.

### Changed

- Visual pass (kill-ai-slop, impeccable, ui-ux-pro-max): secondary text uses
  two contrast tiers (≥4.5:1) instead of 23 ad-hoc dim values; result tiles
  follow the handoff mockup (tinted, not saturated); the footer and status
  chips use theme icons instead of Unicode glyphs; the back button is a
  visible pill; brightness rows say "Display", not "Audio"; System Monitor
  shows memory and disk in GiB with the detail small beside the figure and
  labels the load average; selected text takes the accent colour.
- Empty states: the clipboard explains that nothing was copied yet and
  disables "Copy", notifications centre "No notifications" and disable
  "Clear All", audio greys out sliders without a device.
- The file index leaves out what git ignores inside a repository below
  `$HOME` (`dist/`, `*.log`, generated code), like `fd`: the repository's
  `.gitignore` files only, no global excludes, and a dotfiles repository at
  `$HOME` itself does not count.
- An extension's search rows rank at most like an exact match (score 500):
  exact app and window matches stay above them, so an extension cannot
  claim the top row for every query.
- Rows of chips that scroll sideways (emoji categories, AI models) fade at
  the edge with more behind it instead of cutting a chip in half; the
  dashboard shows its clock once, not again in the strip; the memory card
  says how much there is ("GB of 62.7"); a process's kill button shows on
  the selected or hovered row only; the footer says "Actions" without
  repeating the Ctrl+K already on the search field.

### Fixed

- Confirmations ("Run this command?"), forms, the alias and snippet editors
  and extension details opened behind the palette on layer-shell
  compositors (niri), so a command such as "GitHub: Refresh" seemed to do
  nothing. They now open on the overlay layer above it and take the
  keyboard; closing one gives the keyboard back to the palette.
- Starting with a stored file index of 10 000 files took ~32 ms, more than
  the full scan it replaces; each folder is now judged once instead of once
  per file (~19 ms).
- Four CSS properties GTK rejects (`overflow`, `max-width`, `cursor` ×2) are
  gone; the theme loads without parser warnings.
- Wi-Fi rows no longer touch, process memory bars sit on their row's centre,
  and the monitor's graphs grow from the right edge.
- The palette shows current data as soon as it opens: the clock redraws on
  show and ticks on the minute, the background poller wakes on show instead
  of finishing a one-second sleep, its first tick refreshes everything and
  publishes each value as soon as it is read, and the status strip and views
  redraw within ~100 ms of new data instead of on the next second.
- With the palette open, network, battery and media changes show at once:
  NetworkManager, UPower and MPRIS signals trigger a read instead of waiting
  for the next poll (access-point scan chatter is ignored).

## [0.3.0] — 2026-11-03

### Upgrading

- The database moves from schema 2 to 7 on first start. Clipboard history
  and snippets are then encrypted; the key goes to your keyring (or
  `~/.config/zeshicast/db.key`). An older zeshicast refuses the migrated
  database, so downgrading means starting over with
  `zeshicast --reset-encrypted-data`.
- JSON-RPC extensions (`binaries`) need `protocol = 1` in `extension.toml`.
- Plaintext files from before SQLite (`clipboard.txt`, `recent.txt`,
  `frequencies.txt`) are only imported into an empty database and never
  deleted; once your history is in SQLite, delete them by hand.

### Changed

- Root search shows a file only when the query is part of its name (scattered
  matches stay under `file …`), and an app always ranks above a file with
  the same name: an app's own name now counts on its own, not only joined
  with its command and comment. `files_in_root = false` keeps files out of
  root search entirely.
- The file index is stored in `zeshicast.db` and kept live with inotify:
  search over files works as soon as the daemon starts (no `$HOME` walk),
  files saved while it runs are found within a second, and files saved
  while it was stopped are found on the next start. `files_exclude` (Privacy
  settings) keeps names and paths out. The database moves to schema 4; an
  older zeshicast refuses to open it.
- **Breaking for JSON-RPC extensions:** an `extension.toml` with `binaries`
  must declare `protocol = 1`. Without it (or with another version) the
  binaries are not run, and searching for the extension's name shows why.
  Requests now carry `params.protocol`.
- The first palette show after the daemon starts takes ~115 ms instead of
  ~190 ms: fonts and styles are prepared while the daemon is idle.

### Added

- Quick AI: select text in any window, open the palette and run `fix`,
  `translate` or `summarize`; the answer from the configured AI endpoint
  (Ollama or any OpenAI-compatible one) replaces the selection. The
  selection is read only when the action runs; without a configured model
  the row says what to set. `quick_ai_language` (or `translate_target`)
  picks the translation language.
- systemd user units (`unit …`): failed units first, restart or start in
  one step (restart and stop ask first), and the journal of a unit in the
  output view (`unit <name>` → "Logs").
- System Monitor: pressure stall (PSI) for CPU, memory and I/O, read/write
  rate and busy time per disk, and GPU load and VRAM for amdgpu (clock for
  i915); NVIDIA through `nvidia-smi` only with `gpu_nvidia_smi = true`.
  Parts the system does not report are left out.
- Power: `profile …` switches the power profile through
  power-profiles-daemon (and says so when it is not running); the battery
  comes from UPower when it runs, with the time left or to full on the
  dashboard, from sysfs otherwise.
- Bluetooth (`bt …`, or a device's name in the main search): turn the
  adapter on or off, connect and disconnect paired devices, with their
  battery level. Read from BlueZ over D-Bus; without BlueZ, `bt` says why.
  `bluetooth_enabled = false` turns it off.
- Notification history survives a daemon restart: the newest 100 are saved
  in `zeshicast.db`, encrypted; private mode saves them without a body. The
  database moves to schema 7.
- Clipboard history keeps the original format: rich text (HTML) and copied
  files paste back as they were copied, together with their plain text;
  "Paste as Plain Text" pastes only the text. Copies marked as passwords
  (`x-kde-passwordManagerHint`) and copies from apps in
  `clipboard_ignore_apps` (password managers by default) are never
  recorded. One `wl-paste` watcher instead of two. The database moves to
  schema 6.
- Clipboard history and snippets are encrypted in `zeshicast.db`
  (ChaCha20-Poly1305). The key lives in the Secret Service keyring, or in
  `~/.config/zeshicast/db.key` (0600) without one. Existing rows are
  encrypted on first start. A lost or wrong key shows nothing and says so
  instead of starting over; `zeshicast --reset-encrypted-data` deletes the
  encrypted data and the key. `--export --include-history` carries the key.
  The database moves to schema 5.
- `zeshicast --extension-install <id>`: installs an extension from the git
  registry (`docs/extensions-registry.md`) only on that command. It checks
  the tarball's sha256, unpacks it only inside `extensions/`, refuses a
  manifest that asks for more than the registry entry lists or fails the
  linter, and asks before installing. `--root` installs into a sandbox.
- `mkZeshicastExtension` (flake `lib`): package an extension for NixOS or
  Home Manager; the build runs the linter with the declared capabilities.
- `--extension-lint --allow cap1,cap2`: an error for every manifest
  capability outside the list.
- Extension screen: Enter on an extension's row in the Extension Browser
  shows what its manifest allows, what each command, script and binary asked
  for and was granted, why a blocked one is blocked, and its latest
  permission log entries. Binaries now appear in the browser too.
- Extension permission log: every capability request from an extension is
  recorded as granted, confirmed, cancelled or denied (`extension_audit` in
  `zeshicast.db`, newest 1000 rows, kept in private mode too). The
  Extension Browser (Ctrl+B) shows the latest under "Permission log".
- Binary cache: CI pushes the x86_64-linux package to
  `zeshicast.cachix.org`; `nix build`/`nix run` on the flake offer it via
  `nixConfig`, and the README shows the two `nix.settings` lines for a system
  that uses the flake as an input.
- `docs/extensions.md`: the guide for extension authors (manifest,
  capabilities, JSON-RPC protocol and limits), a JSON Schema for
  `extension.toml` (`resources/extension.schema.json`) and a template
  extension in `packaging/examples/extension-template/` (sh + jq or Python).
- `zeshicast --extension-lint <dir> [--json]`: explains everything the
  loader would silently skip or block in an extension (mistyped keys,
  unknown capabilities, unsafe or missing paths, missing `shell` or
  `protocol`, scripts without metadata, non-executable binaries); exit 1 on
  errors.

### Fixed

- Snippets are no longer written to `snippets.txt` in plaintext after every
  change; the database is the only copy.
- An extension whose `binaries` are refused for lack of `shell` now shows a
  blocked row when you search for its name, like one refused for its
  protocol, instead of vanishing silently.
- `zeshicast-gtk --quit` (or a crash) no longer leaves the clipboard
  watchers (`wl-paste --watch`) and the niri event stream running: they now
  die with the daemon even when it was started outside systemd.
- A script command saved a moment before it runs no longer fails with
  "Text file busy" when the command captures output.

## [0.2.0] — 2026-11-02

### Added

- `zeshicast-gtk --toggle`: one hotkey shows and hides the palette; ready-made
  niri, Hyprland and Sway bindings in the README.
- Enter on a clipboard or snippet row pastes it into the window the palette
  was opened over (via `wtype`, now bundled in the Nix package). Ctrl+Enter
  still copies; Preferences → General switches Enter back to copy.
- "Paste to Active Window" in the action panel (Ctrl+K) of clipboard and
  snippet rows.
- `zeshicast-gtk --dmenu [-p PROMPT] [--password]`: pick a line from stdin,
  print it on stdout, exit 1 on Esc.
- Command ids (`command/weather`, `script/backup-home`):
  `zeshicast-gtk --cmd list` and `--cmd run <id>`, which runs a command as if
  picked with Enter (confirmations and argument forms included).
- `zeshicast://view/<name>`, `zeshicast://search?q=…` and
  `zeshicast://command/<id>` links; the desktop entry registers the scheme
  and the Nix package now installs the desktop entry. A link never runs a
  command by itself, it only selects it.
- "Copy Hotkey Binding" in the action panel of commands: a binding for the
  running compositor that calls `--cmd run <id>`.
- Wrong keyboard layout recovery: `ашкуащч` finds Firefox.
- `ZESHICAST_TRACE=1` timing marks (startup, show → first frame,
  keystroke → results p50/p95, index builds, RSS) and `scripts/measure.sh`
  to turn them into a report.
- Tips under the empty search (Ctrl+K, prefixes, `--toggle`, paste, views),
  one per opening, 30 in total; Preferences → General → Tips turns them off.
- Search in Preferences: matches labels, keys (`clipboard_retention`) and
  keyboard shortcuts, opens the first matching section, and says so when
  nothing matches.
- Preferences → Appearance → Renderer (Cairo, the default, or GL);
  `GSK_RENDERER` still overrides it.

- When another daemon (mako, swaync, dunst…) owns
  `org.freedesktop.Notifications`, zeshicast now names it in a toast and
  the journal and explains the two ways out, instead of silently losing
  notification history and Do Not Disturb.

### Changed

- Fuzzy search ranks exact > prefix > word start > acronym (`vsc` → Visual
  Studio Code) > substring > compact subsequence, counts characters instead
  of bytes (no double penalty for Cyrillic), and no longer matches letters
  scattered across a long name.
- `file …` / `find …` return only files.
- Results appear about 9 ms after a keystroke (p50, was 108 ms): the search
  starts at once after a pause and only debounces (50 ms) inside a burst.

### Fixed

- Files in `~/Downloads` (and other priority folders) were missing from the
  index when another tree under `$HOME` filled it first, or when the
  launcher was started from `/`.
- `zeshicast-gtk --help` printed into the daemon's journal instead of the
  terminal when a daemon was running.
- Paste and "type text" did nothing when the palette ran without a daemon:
  the delay before `wtype` now lives in the child process.
- Script and JSON command timeouts now hold: a command whose shell does not
  exec its last command (Ubuntu's dash), or that leaves a background job on
  its output, is killed with its whole process group at the deadline instead
  of blocking until the leftover process exits.

### Developer

- `rustfmt.toml` pins edition 2024, so editors' bare `rustfmt` agrees with
  `cargo fmt`; `scripts/pre-commit` runs fmt and clippy.
- One module for all gtk4-layer-shell FFI (`src/ui/layer_shell.rs`).

## 0.1.0 — baseline (2026-05-18 … 2026-10-07)

Unreleased development history before this changelog (170 commits): the
GTK4 palette and daemon, built-in notification server, clipboard history,
MPRIS media, audio, network, system monitor, dashboard, window grid,
commands/scripts/extensions with the capability ceiling, and the security
reviews of 2026-08-23, 2026-09-11 and 2026-10-04. See `git log` and
`docs/` for details.
