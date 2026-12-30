# zeshicast

Raycast-like launcher for Wayland (built for niri), written in Rust + GTK4 (4.14 or newer).
The resident daemon is also a **self-contained service layer**: it is its own
freedesktop **notification daemon** (no swaync/dunst needed), reads media via
**MPRIS over D-Bus** (no playerctl), and records **text + image** clipboard
history. The headless `zeshicast` CLI works without any GUI dependency; the
GTK4 launcher and daemon are behind the `gui` feature, and the D-Bus services
they share with the CLI (MPRIS, NetworkManager) behind `desktop`.

See [docs/README.md](docs/README.md) for the complete documentation sitemap and [docs/vicinae-parity-roadmap.md](docs/vicinae-parity-roadmap.md) for the roadmap. For threat model and local data handling, read [docs/security.md](docs/security.md) and [docs/privacy.md](docs/privacy.md).
For contributor workflows, read [docs/development.md](docs/development.md).

## Why zeshicast

- **A command center, not just a launcher.** One resident daemon is your
  notification server, clipboard history (text and images), media controls,
  audio and network panel, system monitor and window grid. On a bare niri or
  Hyprland session it replaces mako/swaync, cliphist, playerctl and a btop
  window, and the palette opens on any of them: `--view media`.
- **Extensions you can read before you trust them.** Commands, scripts and
  extensions declare capabilities (`shell`, `network`, `filesystem`, `clipboard_read`, …); the
  manifest sets a ceiling no command can exceed, destructive actions ask
  first, and every process goes through one execution gate. No Node runtime,
  no store server, no auto-update.
- **Nothing leaves the machine unless you ask.** No telemetry, no update
  checks. The network is used only by features you invoke: AI (local Ollama by
  default), translation, an extension that declares `network`, and album art
  your media player points to. Timing marks (`ZESHICAST_TRACE=1`) stay in your
  journal.
- **Wayland-native and Nix-first.** layer-shell palette, `--toggle` on one
  hotkey, Enter pastes into the window you came from, `--dmenu` for scripts,
  `zeshicast://` links; a flake with NixOS and Home Manager modules.

### How it compares

[Vicinae](https://github.com/vicinae/vicinae) is the closest project and the
better pick if you want breadth today: Raycast-compatible React extensions
and both stores, a browser tab switcher, snippet expansion, more polish. zeshicast trades that breadth for a built-in service
layer and a smaller, auditable extension model. Raycast itself does not run on
Linux. The full comparison, including where zeshicast is behind, is in
[docs/product-review-2026-11-02.md](docs/product-review-2026-11-02.md)
(Russian).

| | zeshicast | Vicinae |
| --- | --- | --- |
| Language / toolkit | Rust, GTK4 | C++, Qt |
| Extensions | TOML commands, scripts, JSON-RPC executables under a capability ceiling | React/TypeScript (Raycast API), script commands |
| Notification server | built in | — |
| Clipboard history | text + images | yes |
| Media, audio, network, system monitor | built-in views | volume control |
| dmenu mode | `--dmenu` | yes |

### Non-goals

- A Node/React runtime or the Raycast extension API.
- A hosted extension store (a git/Nix registry is planned instead).
- X11, macOS or Windows.
- Telemetry of any kind; measurements stay local.

## Screenshots

![Dashboard](docs/img/dashboard.png)

| | |
| --- | --- |
| **Search**: apps, commands and views in one list | **Actions**: Ctrl+K on any result |
| ![Search](docs/img/search.png) | ![Actions](docs/img/actions.png) |
| **Media**: any MPRIS player, with cover art and a scrubber | **Audio**: output and input devices with their volumes |
| ![Media](docs/img/media.png) | ![Audio](docs/img/audio.png) |
| **Notifications**: the built-in freedesktop notification server | **Network**: Ethernet, Wi-Fi and VPN |
| ![Notifications](docs/img/notifications.png) | ![Network](docs/img/network.png) |
| **Clipboard**: history with a preview | **System monitor**: load, memory, disks and processes |
| ![Clipboard](docs/img/clipboard.png) | ![System monitor](docs/img/system.png) |
| **Window grid**: tile the focused window from the keyboard | **Preferences**: settings save as you change them |
| ![Window grid](docs/img/grid.png) | ![Preferences](docs/img/preferences.png) |
| **Light theme** | |
| ![Dashboard, light theme](docs/img/dashboard-light.png) | |

The screenshots come from `scripts/readme-shots.sh`. It runs a headless sway session
with a temporary home and its own PipeWire. The audio devices, the player, the networks,
the notifications and the clipboard are staged. The app list and the system figures come
from the machine that ran the script.

## Install on NixOS (flake)

The flake builds both binaries and ships a NixOS module that runs the daemon
(warm index + notification server + clipboard capture) as a graphical-session
systemd **user** service.

```nix
# flake.nix of your system config
{
  inputs.zeshicast.url = "github:zeshi09/zeshicast";

  outputs = { nixpkgs, zeshicast, ... }: {
    nixosConfigurations.mybox = nixpkgs.lib.nixosSystem {
      modules = [
        zeshicast.nixosModules.default
        { services.zeshicast.enable = true; }
      ];
    };
  };
}
```

**Binary cache.** CI pushes the x86_64-linux package to
[zeshicast.cachix.org](https://zeshicast.cachix.org), so you do not compile
the Rust and GTK stack yourself. A flake used as an input does not pass its
`nixConfig` on, so add the cache to your system:

```nix
nix.settings = {
  extra-substituters = [ "https://zeshicast.cachix.org" ];
  extra-trusted-public-keys = [
    "zeshicast.cachix.org-1:9k2D8swRlc37eU3btozmayHyiGWZCsW1onatwBkkl9I="
  ];
};
```

The cached build is the one pinned by this repository's `flake.lock`: with
`inputs.zeshicast.inputs.nixpkgs.follows = "nixpkgs"` the package is built
against your nixpkgs instead and nothing comes from the cache. Only `main`
is pushed; a tag is cached once main has reached it.

`nixos-rebuild switch`, then:

```bash
systemctl --user status zeshicast        # the daemon (owns org.freedesktop.Notifications)
systemctl --user restart zeshicast
```

Bind a key to toggle the launcher: the first press shows it (instantly, from
the running daemon), the second press hides it. Without a daemon, `--toggle`
simply opens the launcher.

```kdl
// niri — ~/.config/niri/config.kdl
binds { Mod+Space { spawn "zeshicast-gtk" "--toggle"; } }
```

```ini
# Hyprland — ~/.config/hypr/hyprland.conf
bind = SUPER, SPACE, exec, zeshicast-gtk --toggle
```

```ini
# Sway — ~/.config/sway/config
bindsym $mod+space exec zeshicast-gtk --toggle
```

`--toggle` combines with a view: `zeshicast-gtk --toggle --clipboard` gives
clipboard history its own key.

> The notification server owns `org.freedesktop.Notifications` — **disable any
> other notification daemon** (swaync / mako / dunst) or it won't acquire the
> name. Only one process can own it.

Without the module you can also just `nix run github:zeshi09/zeshicast`
(launches the GTK launcher), or add `zeshicast.packages.${system}.default` to
`environment.systemPackages` and bind/spawn the binaries yourself.

## Install with Home Manager (flake)

Use the Home Manager module, not the NixOS module:

```nix
# flake.nix of your Home Manager config
{
  inputs.zeshicast.url = "github:zeshi09/zeshicast";

  outputs = { nixpkgs, home-manager, zeshicast, ... }: {
    homeConfigurations.myuser = home-manager.lib.homeManagerConfiguration {
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
      modules = [
        zeshicast.homeManagerModules.default
        { services.zeshicast.enable = true; }
      ];
    };
  };
}
```

If your Home Manager config is imported from a NixOS flake, put the same import
inside `home-manager.users.<name>`:

```nix
{
  home-manager.users.myuser = {
    imports = [ inputs.zeshicast.homeManagerModules.default ];
    services.zeshicast.enable = true;
  };
}
```

`homeManagerModules.default` installs the package through `home.packages` and
creates the `zeshicast` systemd user service. Do not import
`zeshicast.nixosModules.default` in a pure Home Manager configuration: that
module uses NixOS-only options such as `environment.systemPackages`.

## Run from a checkout

```bash
cargo run --bin zeshicast -- firefox          # headless CLI
nix build && ./result/bin/zeshicast-gtk       # built GTK launcher
# Dev (Wayland overlay):
nix develop --command cargo run --features gui,layer-shell --bin zeshicast-gtk
# Without layer-shell (fallback):
nix develop --command cargo run --features gui --bin zeshicast-gtk
```

> The launcher defaults to `GSK_RENDERER=cairo` (the GTK Vulkan/NGL renderer
> clips glyph tops on some drivers). Switch to GPU rendering with Preferences →
> Appearance → Renderer → GL (after a restart), or per run with
> `GSK_RENDERER=ngl`, which always wins. `scripts/measure.sh --gui` compares both.

Results carry Raycast-style metadata: title, subtitle, category, score and icon.
The GTK launcher renders this as a compact command list with action buttons.
Secondary actions (copy value, open folder, pin, unpin, set alias) are available
in the action panel.

## Built-in queries

```text
firefox                   Search installed .desktop apps (reads XDG_DATA_DIRS)
file invoice              Search files under $HOME (a live index, kept between restarts), open via xdg-open
calc (12 + 8) / 5         Evaluate an expression
shell systemctl status    Run a shell command
system lock               Lock screen
system suspend            Suspend machine
system settings           Open desktop settings
system restart            Reboot
system power              Power off
proc firefox              Search processes and build kill actions
audio vol                 Volume up/down, mute, mic mute
audio brightness          Brightness up/down
media next                MPRIS playback controls over D-Bus
notify dnd                Notification history and DND (built-in D-Bus server)
net wifi                  Toggle Wi-Fi, open network settings
bt headphones             Bluetooth: power, connect/disconnect paired devices
profile performance       Switch the power profile (power-profiles-daemon)
unit syncthing            systemd user units: restart/start/stop, journal
fix / translate / summarize
                          AI on the selected text, pasted over it
niri screenshot           Interactive screenshot (region)
niri workspace            Focus next/previous workspace, move window
hypr fullscreen           Hyprland: fullscreen, float, close, workspaces
sway reload               Sway: reload, fullscreen, float, close, workspaces
win firefox               Focus a running window (niri/Hyprland/sway)
ai explain monads         Ask local AI through Ollama; response copied to clipboard
trans hello in ru         Translate via LibreTranslate — result copied to clipboard
translate hi in de        Same as trans, explicit prefix
clip password             Search clipboard history
```

`system restart` and `system power` are only returned for explicit `system ...`
queries. `ai`, `trans`/`translate`, `niri`, `hypr`, and `sway` results are only
shown for their respective prefixes.

App detection reads `$XDG_DATA_HOME` and `$XDG_DATA_DIRS` so NixOS paths like
`/run/current-system/sw/share/applications` are discovered automatically.
Flatpak apps in `~/.local/share/flatpak/exports/share/applications` and
`/var/lib/flatpak/exports/share/applications` are also included.
App icons are sourced from the `Icon=` field in each `.desktop` file.
The binary stem (e.g. `zen-beta`) is added to the search haystack so typing
the executable name finds the app.

## GTK shortcuts

The same list as in Preferences → Keyboard and `zeshicast-gtk --help`
(generated from `src/ui/shortcuts.rs`, and checked by a test):

```text
  your launcher shortcut  Open launcher
  Ctrl+K                  Open action panel
  Ctrl+S                  Snippets
  Ctrl+D                  Dashboard
  Ctrl+T                  System monitor
  Ctrl+I                  AI chat
  Ctrl+M                  Media
  Ctrl+O                  Audio
  Ctrl+N                  Network
  Ctrl+U                  Notifications
  Ctrl+H                  Clipboard
  Ctrl+B                  Extensions
  Ctrl+E                  Emoji
  Ctrl+F                  Fonts
  Ctrl+,                  Preferences
  Ctrl+Z                  Undo
  ↑ / ↓                   Navigate results
  PgUp / PgDn             Move by a page
  Home / End              First / last result
  Enter                   Open or run selected
  Ctrl+Enter              Copy selected
  Ctrl+P                  Pin / Unpin
  Ctrl+Shift+F            Show in files
  Tab                     Cycle focus
  Esc                     Clear query, then close
  =                       Calculator mode
  ↑ / ↓                   Move
  Enter                   Run (Actions)
  Ctrl+K                  Close (Actions)
  Esc                     Back
  Enter                   Copy (Clipboard, Snippets)
  Delete                  Delete entry (Clipboard)
  Ctrl+Delete             Clear history (Clipboard)
  Delete                  Delete snippet (Snippets)
  Ctrl+E                  Edit snippet (Snippets)
  Enter                   Open (Notifications, Dashboard)
  Delete                  Dismiss (Notifications)
  Enter                   Pick first result (Emoji)
  ↓ / arrows              Enter and move in grid (Emoji)
  Tab                     Outputs / inputs (Audio)
  Enter                   Activate (Audio)
  ← / →                   Move (Dashboard)
  Space                   Play / pause (Media)
  Enter                   Connect (Network)
  Enter                   Details (Extensions)
  Space                   On / off (Extensions)
  Delete                  Terminate (System monitor)
  hjkl, arrows            Snap window (Window grid)
```

Enter opens an application, file, link or view, runs a command or script
(with a form first when it needs arguments), and copies a value. On a
clipboard, snippet or emoji result it pastes into the previous window
(Preferences → General → "Enter on clipboard, snippet and emoji results":
Paste/Copy).

## Open a view directly

Convenience flags jump straight to a view (works against the running daemon):

```bash
zeshicast-gtk --view clipboard      # or --clipboard
zeshicast-gtk --view dashboard      # --dashboard, --network, --media, --audio,
zeshicast-gtk --view media          # --ai, --system, --notifications, --emoji, --fonts
```

## Commands by id and `zeshicast://` links

Every command and script has a stable id, `<kind>/<slug of its name>`:

```bash
zeshicast-gtk --cmd list                    # command/docker-containers	Docker Containers …
zeshicast-gtk --cmd run command/weather     # run it as if picked with Enter
```

`--cmd run` takes exactly the path Enter takes: commands that run code still
ask for confirmation, and missing arguments still open the form. An unknown or
ambiguous id is reported on your terminal with exit code 1. Bind one to a key:

```kdl
binds { Mod+W { spawn "zeshicast-gtk" "--cmd" "run" "command/weather"; } }
```

The desktop entry registers the `zeshicast://` scheme:

```text
zeshicast://view/clipboard                  open a view
zeshicast://search?q=invoice                open the palette with a query
zeshicast://command/command/weather         put a command in the search
```

A link never runs anything by itself, because it can come from any web page or
chat message: a command link only selects the command, and you press Enter.

## dmenu mode

```bash
git branch --format='%(refname:short)' | zeshicast-gtk --dmenu -p Branch
```

Prints the chosen line and exits 0; Esc exits 1. With no matching line, Enter
prints what you typed. `--password` hides the input and prints it; it has no
list and does not read stdin, so it can be bound to a hotkey. Without
`--password` the lines must be piped in. Runs as its own short-lived process,
so it works with or without the daemon.

## CLI usage

```bash
zeshicast                       Start interactive REPL
zeshicast firefox               Print matching actions and exit
zeshicast -- --foo              Search for text that starts with a dash
zeshicast --help | --version    Print the usage or the version (-h, -V)
zeshicast --export [file]       Export config to tar.gz, excluding API keys by default
zeshicast --export [file] --include-secrets[=true|false]
                                Export config including API keys and secret-like preferences
zeshicast --export [file] --include-history[=true|false]
                                Also export clipboard and usage history
zeshicast --import file.tar.gz  Import config from tar.gz
zeshicast --extension-lint DIR [--json] [--allow cap1,cap2]
                                Check an extension; exit 1 on errors
zeshicast --extension-install ID [--registry FILE|URL] [--root DIR] [--yes]
                                Install an extension from the registry after
                                checking its sha256 and permissions
                                (docs/extensions-registry.md)
zeshicast --reset-encrypted-data [--yes]
                                Delete history, snippets and their key when the
                                key is lost (docs/privacy.md)
```

Options are read only as the first argument, so `zeshicast shell ls -h` is a
query. An unknown option, a missing value or an extra argument is an error on
stderr with exit code 2.

## Daemon mode

A hidden resident GTK process keeps the launcher index warm for instant display,
**owns `org.freedesktop.Notifications`** (records every notification into the
history) and records clipboard changes (text + images). On NixOS use the flake
module above; otherwise run it directly:

```bash
zeshicast-gtk --daemon    # start the resident daemon
zeshicast-gtk             # pop the launcher window (forwards to the daemon)
zeshicast-gtk --quit      # stop the daemon
```

`--daemon` never takes over a launcher that was started without it (the hotkey
was pressed before the daemon was up): that process keeps its open palette and
leaves once the palette is closed and its background work is done, and the new
`--daemon` exits with code 75 so that systemd (`Restart=on-failure`) starts it
again. While a daemon is running, `--daemon` exits with code 3 and leaves it
alone.

Clipboard/notification capture happens while the daemon holds the session; the
launcher is a single GApplication instance, so re-invoking `zeshicast-gtk` just
shows the existing daemon's window. The notification server can record history
only if it owns `org.freedesktop.Notifications`; if another daemon already owns
that D-Bus name, zeshicast logs the conflict and notification history/DND actions
will not reflect that external daemon.

## Non-Nix install

```bash
scripts/install-user.sh --enable-daemon --start-daemon
```

Installs binaries to `~/.local/bin`, desktop entries to
`~/.local/share/applications`, and a systemd user service to
`~/.config/systemd/user/zeshicast-gtk.service`.

The script builds with `--features gui`, using the flake devShell when `nix` is
available (otherwise your system toolchain). Add `--layer-shell` to also enable
the wlr-layer-shell overlay. On a non-Nix system the build needs the `gtk4`,
`gtk4-layer-shell`, `glib`, `pango`, `gdk-pixbuf`, `graphene`, `cairo`, and
`wayland` development packages discoverable through `pkg-config`.

```bash
systemctl --user status zeshicast-gtk.service
systemctl --user restart zeshicast-gtk.service
systemctl --user enable zeshicast-gtk.service
systemctl --user disable zeshicast-gtk.service
```

The non-Nix unit is installed under `graphical-session.target` so the daemon
starts with the desktop session and stops with it. If your distro or compositor
does not start that target, keep the same unit and attach it to
`default.target` instead:

```bash
systemctl --user add-wants default.target zeshicast-gtk.service
```

## Runtime Dependencies

The GTK launcher is a Wayland/GTK4 application. Build-time dependencies are
provided by the Nix flake; non-Nix installs need GTK4, GLib, gdk-pixbuf, Pango,
Cairo, Wayland, and optionally `gtk4-layer-shell` when building
`--features gui,layer-shell`. A headless build that keeps media control and the
NetworkManager providers needs GLib and builds with `--features desktop`.

Runtime integrations use session tools when present:

- `wl-copy`/`wl-paste` for Wayland clipboard capture and copy-back;
- `xclip` as a clipboard fallback on X11-style sessions;
- compositor tools for compositor-specific actions and window switching:
  `niri`, `hyprctl`, or `swaymsg`;
- `wpctl` for PipeWire/WirePlumber audio controls;
- `nmcli` and `ip` for NetworkManager/network views;
- `brightnessctl` for brightness actions;
- `grim`/`slurp` for screenshot actions in some compositor command sets;
- `wtype` to paste clipboard/snippet rows into the active window (Enter) and
  for the "type text" secondary action; without it Enter only copies and says
  so. The flake package already puts it on `PATH`.

The Nix package wraps `wl-clipboard` and `wtype` into PATH. The other tools are expected to
come from the user's graphical session or system packages; missing tools usually
make the related action fail or disappear rather than preventing the launcher
from starting.

With the NixOS or Home Manager module, declare optional runtime tools explicitly:

```nix
{
  services.zeshicast = {
    enable = true;
    extraRuntimePackages = with pkgs; [
      wireplumber     # wpctl audio controls
      networkmanager  # nmcli network controls
      iproute2        # ip address snapshots
      brightnessctl
      bluez           # bluetoothctl
      wtype
      grim
      slurp
      xclip
    ];
  };
}
```

Compositor tools (`niri`, `hyprctl`, `swaymsg`) should normally come from the
running compositor package or session configuration.

## Wayland hotkey

Bind this command in your compositor:

```bash
~/.local/bin/zeshicast-gtk
```

```ini
# Niri
spawn-at-startup "~/.local/bin/zeshicast-gtk" "--daemon"
# bind in config.kdl: key "Super+Space" { spawn "~/.local/bin/zeshicast-gtk"; }

# Hyprland
bind = SUPER, SPACE, exec, ~/.local/bin/zeshicast-gtk

# sway / i3
bindsym $mod+space exec ~/.local/bin/zeshicast-gtk
```

Start the daemon in one way only: either the systemd unit or
`spawn-at-startup`. A second `--daemon` exits with code 3, so the unit
stays down as long as the first one runs, and nothing restarts that one.

For GNOME/KDE, add the command through the desktop environment keyboard shortcuts
settings.

### Volume and brightness keys with an on-screen level

Bind the volume keys to `zeshicast-gtk --volume …` instead of `wpctl`: the
daemon changes the volume (raising it unmutes, as GNOME does) and shows a
level at the bottom of the screen at once, also under Do Not Disturb. The
palette does not open. `volume_max = "150"` allows PipeWire's boost above
100 %. `--brightness +10|-10|60` does the same for a laptop's backlight
(never below 1 %); external monitors (DDC/CI) are not supported.

```kdl
// niri, config.kdl
XF86AudioRaiseVolume allow-when-locked=true { spawn "zeshicast-gtk" "--volume" "+5"; }
XF86AudioLowerVolume allow-when-locked=true { spawn "zeshicast-gtk" "--volume" "-5"; }
XF86AudioMute        allow-when-locked=true { spawn "zeshicast-gtk" "--volume" "mute"; }
XF86AudioMicMute     allow-when-locked=true { spawn "zeshicast-gtk" "--mic-mute"; }
// laptops: the panel backlight, through logind (no root, no udev rules)
XF86MonBrightnessUp   allow-when-locked=true { spawn "zeshicast-gtk" "--brightness" "+10"; }
XF86MonBrightnessDown allow-when-locked=true { spawn "zeshicast-gtk" "--brightness" "-10"; }
```

```ini
# Hyprland
bindel = , XF86AudioRaiseVolume, exec, zeshicast-gtk --volume +5
bindel = , XF86AudioLowerVolume, exec, zeshicast-gtk --volume -5
bindl  = , XF86AudioMute, exec, zeshicast-gtk --volume mute

# sway
bindsym XF86AudioRaiseVolume exec zeshicast-gtk --volume +5
bindsym XF86AudioLowerVolume exec zeshicast-gtk --volume -5
bindsym XF86AudioMute exec zeshicast-gtk --volume mute
```

## Config

```text
~/.config/zeshicast/quicklinks.txt   lines: Name | tag1,tag2 = https://example.com?q={{query}}
~/.config/zeshicast/commands/*.toml  custom command TOMLs
~/.config/zeshicast/extensions/*/extension.toml  local extension manifests
~/.config/zeshicast/preferences.toml global extension preferences
~/.config/zeshicast/zeshicast.db     SQLite snippets, clipboard and usage history
~/.cache/zeshicast/clipboard/        cached clipboard image PNGs
~/.config/zeshicast/aliases.txt      lines: ff = Firefox
~/.config/zeshicast/pins.txt         lines: App:Firefox or Firefox
```

Pins and aliases can be set from the CLI action menu or the GTK action panel.
Clipboard rows are retained according to `clipboard_retention` and cached image
PNGs are pruned when history is pruned, individual image entries are deleted, or
clipboard history is cleared.

### Placeholders

```text
{{query}}           current search query
{{arg:name}}        typed command argument
{{pref:name}}       extension preference value
{{clipboard}}       latest clipboard history entry
{{date}}            local date as YYYY-MM-DD
{{time}}            local time as HH:MM:SS
{{datetime}}        local date and time
{{date:%d.%m.%Y}}   custom chrono/strftime format
{{time:%H:%M}}      custom time format
{{calc:2 + 2}}      calculator result
{{uuid}}            a fresh identifier, generated locally
```

`{{uuid}}` is not RFC 4122: it formats the current nanosecond timestamp into
UUID *shape* (`xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx`) so a command has a unique
string to work with. It is not a random, unguessable identifier — do not use it
as a token or a secret.

### Quicklinks and snippets

```text
# ~/.config/zeshicast/quicklinks.txt
Google    | web,search = https://www.google.com/search?q={{query}}
GitHub    | dev,search = https://github.com/search?q={{query}}

```

Snippets are kept in `zeshicast.db`, not in a text file: add and edit them in
the snippet manager (Ctrl+S) or with "Create snippet" in the search. Their text
takes the same placeholders:

```text
{{date}}
{{date:%d.%m.%Y}} {{time:%H:%M}}
Query: {{query}}, Clipboard: {{clipboard}}
Total: {{calc:100 * 1.2}}
```

A `snippets.txt` from an older version is imported once at the first start and
renamed to `snippets.txt.migrated`.

Tags are optional. Search matches both names and tags.

## Security And Privacy Notes

Custom commands are local extensions and can execute shell commands if they
declare the `shell` capability. Treat command TOML files like scripts: install
only commands you trust, review placeholders, and prefer the narrowest
permissions needed. Zeshicast shell-quotes placeholder values before `sh -c`,
but the command template itself is still executable code.

Clipboard history, notification history, recent usage, aliases, pins, and
preferences are local state. Clipboard/usage history lives in
`~/.config/zeshicast/zeshicast.db`; image clipboard entries additionally write
PNG files under `~/.cache/zeshicast/clipboard/`. Use Preferences > Privacy to
pause/disable clipboard capture, disable image capture, or adjust retention.
`zeshicast --export` excludes API keys and secret-like preference keys by
default; pass `--include-secrets` only for trusted backups.

A command, script or binary switched off in the Extension browser (Ctrl+B) is
left out of the search and of `--cmd`; the list is kept in
`~/.config/zeshicast/disabled.txt`.

See [docs/security.md](docs/security.md) and [docs/privacy.md](docs/privacy.md)
for the full threat model and storage policy.

### Custom commands (argv mode)

Prefer `argv` mode for commands that do not need shell syntax. Placeholders are
expanded into individual process arguments, so they do not need shell quoting
and cannot inject extra shell syntax:

```toml
# ~/.config/zeshicast/commands/git-log.toml
name = "Git Log"
mode = "argv"
keyword = "git-log"
argument_hint = "<path>"
program = "git"
args = ["log", "--oneline", "-20", "--", "{{arg:path}}"]
description = "Show recent commits"
tags = ["git", "repo"]
arguments = [
  { name = "path", type = "path", required = true }
]
```

Use `shell` mode only when you need pipelines, redirects, command chaining, or
other shell features.

### Custom commands (shell mode)

```toml
# ~/.config/zeshicast/commands/deploy.toml
name = "Deploy"
mode = "shell"
keyword = "deploy"
argument_hint = "<env> <service>"
command = "cd {{pref:workspace}} && deploy --env {{arg:env}} --service {{arg:service}} --force {{arg:force}}"
description = "Deploy a service"
tags = ["work", "devops"]
icon = "utilities-terminal-symbolic"
permissions = ["shell"]
arguments = [
  { name = "env",     type = "enum", required = true, options = ["dev", "prod"] },
  { name = "service", type = "text", required = true },
  { name = "force",   type = "bool", default = "false" }
]

[preferences]
workspace = "~/Code"

[env]
DEPLOY_ENV   = "{{arg:env}}"
DEPLOY_TOKEN = "{{pref:deploy_token}}"
```

For `shell`/`json` modes, `name` and `command` are required. For `argv` mode,
`name` and `program` are required and `args` is optional. Optional fields:
`category`, `keyword`, `argument_hint`, `arguments`, `preferences`, `env`,
`description`, `tags`, `icon`, `permissions`.

A keyword enables direct command mode: `deploy prod api worker` sets `{{query}}`
to `prod api worker`, `{{arg:env}}` to `prod`, and `{{arg:service}}` to
`api worker`. Supported argument types: `text`, `number`, `path`, `bool`, `enum`.
Commands with missing required arguments are shown as disabled warning actions
until the input is complete. Shell and JSON producer commands run through
`sh -c`; argv commands run as `program` plus `args` directly.

> **Placeholders are quoted for the shell that reads the command, and only that
> one.** Substituted values (`{{query}}`, `{{clipboard}}`, `{{arg:*}}`,
> `{{pref:*}}`, …) are escaped for the context they land in before reaching
> `sh -c`: `--env {{arg:env}}`, `--env "{{arg:env}}"` and `'prefix {{arg:env}}'`
> are equally safe; prefer the unquoted form for readability. The guarantee ends
> where text is parsed again (`sh -c "…{{query}}"`, `eval`, `ssh host cmd
> {{query}}`, an `awk` program): there the value runs as code. Pass it as an
> argument instead (`sh -c 'cmd -- "$1"' sh {{query}}`), and put `--` before a
> value that could start with `-`. A placeholder inside a here-document body is
> escaped for that body too. Where no escaping is safe (a value containing a line
> equal to the delimiter, arithmetic, `"${name:-…}"`), the placeholder stays as
> text. See [docs/security.md](docs/security.md#placeholder-handling) for the
> exact rules.

`[env]` values are expanded with the same placeholders as `command` and injected
only into that command process.

`permissions` is enforced for high-risk actions. Shell-mode commands require
`"shell"` or they are shown as blocked actions. JSON-mode commands also require
`"shell"` to execute their producer command, and returned actions require
matching capabilities: `"shell"`, `"network"`/`"open_url"`,
`"filesystem"`/`"open_path"`, and `"clipboard_write"`. Argv-mode commands run
without a shell, but they still execute local code: extensions must grant
`"shell"` (or `"exec"`) in the manifest, and argv actions always ask for
confirmation. Commands with required arguments that lack `"shell"` are blocked
instead of offering an argument form.

### Custom commands (JSON mode)

```toml
# ~/.config/zeshicast/commands/search-docs.toml
name = "Search Docs"
mode = "json"
keyword = "docs"
argument_hint = "<query>"
command = "my-doc-search {{query}}"
permissions = ["shell", "network", "clipboard_write"]
arguments = [
  { name = "query", type = "text", required = true }
]
```

The command stdout must be a JSON array (or `{"results": [...]}`) of objects:

```json
[
  {
    "title": "Rust",
    "subtitle": "Open rust-lang.org",
    "icon": "emblem-web-symbolic",
    "action": { "type": "open_url", "value": "https://www.rust-lang.org" }
  },
  {
    "title": "Copy crate name",
    "action": { "type": "copy", "value": "gtk4" }
  }
]
```

Supported action types: `open_url`, `open_path`, `copy`, `shell`, `none`.
Actions whose capabilities are not declared are shown as blocked warning
results instead of being executable.
JSON commands execute only on direct keyword invocation, e.g. `docs gtk listbox`.

### Example extension pack

Ready-to-copy examples are in `packaging/examples/commands/`:

```text
github.toml     gh <query>       — open GitHub search in browser
weather.toml    weather <city>   — open wttr.in forecast
dict.toml       dict <word>      — open Merriam-Webster
docker-ps.toml  docker <filter>  — list running containers (JSON mode, Enter stops)
git-log.toml    git-log <path>   — show recent commits in pref:workspace
```

Copy any file to `~/.config/zeshicast/commands/` to enable it.

### Local extension manifests

The full guide for extension authors — manifest, capabilities, the JSON-RPC
protocol, limits and a template to copy — is [docs/extensions.md](docs/extensions.md).

For multi-command local extensions, create a directory under
`~/.config/zeshicast/extensions/` with an `extension.toml` manifest:

```text
~/.config/zeshicast/extensions/git-tools/
  extension.toml
  git-log.toml
  scripts/status.sh
```

```toml
# ~/.config/zeshicast/extensions/git-tools/extension.toml
id = "example.git-tools"
name = "Git Tools"
version = "0.1.0"
# JSON-RPC protocol the binaries speak; required when `binaries` is set.
protocol = 1
capabilities = ["shell", "filesystem"]
commands = ["git-log.toml"]
scripts = ["scripts/status.sh"]
# Executable JSON-RPC extensions (optional). Require capabilities = ["shell"].
binaries = ["bin/git-tools"]
```

`commands` points to normal command TOML files (`*.toml` only), `scripts` points
to Raycast/Vicinae-style script commands with metadata comments, and `binaries`
points to executable JSON-RPC extensions. Paths are relative to the extension
directory; absolute paths and `..` entries are ignored. `binaries` are loaded
only when the manifest grants `capabilities = ["shell"]` and names the
protocol they speak, `protocol = 1`. A missing or different version keeps
them from running at all; the extension then shows up in search with the
reason (update zeshicast or the extension). Every request carries the host's
version as `params.protocol`.

Manifest capabilities are a **ceiling, not a grant**: each command and script
must also declare the permissions it needs (`effective = declared ∩ manifest`),
so a command inside an extension with `capabilities = []` cannot self-grant
`permissions = ["shell"]`. The extension browser groups entries by extension
id/name/version.

### Global preferences

```toml
# ~/.config/zeshicast/preferences.toml
workspace  = "/home/me/Code"
default_env = "dev"
```

The global file overrides per-command `[preferences]` defaults. Supported TOML
scalar types: string, integer, float, boolean.

Edit via `Ctrl+,` in the GTK launcher or directly in the file.

### AI and translate preferences

The block below shows the built-in defaults from `PREFERENCE_DEFAULTS`
(`src/ui/preferences.rs`); edit as needed:

```toml
# ~/.config/zeshicast/preferences.toml
ai_provider        = "ollama"                      # set to "openai" for /v1/chat/completions
ui_font_family    = "Outfit, Inter, Noto Sans, sans-serif"
ui_font_size      = "15"
show_status_strip  = "true"
status_items       = "clock,date,network,battery,audio,media,layout"
dashboard_enabled  = "true"
network_enabled    = "true"
media_enabled      = "true"
notifications_enabled = "true"
notifications_history_enabled = "true"
clipboard_history_enabled = "true"
clipboard_private_mode = "false"
clipboard_retention = "100"
clipboard_capture_images = "true"
export_include_secrets = "false"
ai_enabled         = "true"
dashboard_poll_interval_ms = "1000"
ollama_endpoint    = "http://localhost:11434"
ollama_model       = "llama3.2:3b"
ai_endpoint        = "https://api.openai.com/v1"   # used when ai_provider = "openai"
ai_model           = "gpt-4o-mini"
ai_api_key         = ""
translate_endpoint = "http://localhost:5000"
translate_api_key  = ""
translate_target   = "en"
```

## Implemented features

```text
Core search        apps (.desktop, XDG_DATA_DIRS), files, calculator, shell
Quicklinks         keyword-triggered browser URLs with placeholders
Snippets           copy-to-clipboard text templates with placeholders
Custom commands    shell and JSON modes, typed args, forms, env, preferences
User memory        recent actions, pins, aliases
Action UX          primary action, secondary actions, action panel (Ctrl+K)
Clipboard history  GTK daemon records text + images; thumbnails, copy-back
Placeholders       {{query}} {{arg:}} {{pref:}} {{clipboard}} {{date}} {{calc:}}
System actions     lock, suspend, settings, restart, power off
Process actions    search running processes, build kill actions
Audio actions      volume up/down, mute, mic mute, brightness
Network actions    Wi-Fi toggle, network settings
Niri actions       screenshot, workspaces, window control (niri msg)
Hyprland actions   screenshot, fullscreen, float, close, workspaces (hyprctl)
Sway actions       screenshot, fullscreen, float, close, workspaces (swaymsg)
Window switching   win <query> — focus open windows (niri/Hyprland/sway, live query)
AI chat            Ollama-compatible local endpoint, OpenAI-compatible quick mode optional
Dashboard          optional control view with clock, system, network, audio, media, notifications
System monitor     /proc stats, thermal sensors, top process list, terminate selected process
Network view       interfaces, IP/MAC copy, DNS, NetworkManager Wi-Fi/VPN snapshot and actions
Media view         MPRIS over D-Bus — album art, scrubber, prev/seek/play/next
Notifications      built-in freedesktop D-Bus server — history, DND, dismiss/clear
Translation        LibreTranslate with language suffix (trans hello in ru)
GTK4 launcher      Layer-shell overlay (Wayland), daemon mode, clipboard monitor
Command forms      GTK form panel for commands with missing required arguments
Extension browser  Ctrl+B — list and inspect all custom commands
Preferences editor Ctrl+, — edit UI/privacy/AI/integration settings without touching files
Permission field   enforced capabilities: shell, network/open_url, filesystem/open_path, clipboard_write
Import/export      zeshicast --export / --import; export excludes API keys unless explicitly enabled
Example extensions packaging/examples/commands/ — github, weather, dict, docker, git
Nix flake          packages, apps (nix run), NixOS module (systemd user service)
```
