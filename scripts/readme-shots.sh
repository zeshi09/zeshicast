#!/usr/bin/env bash
# README screenshots for zeshicast.
#
#   scripts/readme-shots.sh [out-dir]      (default: docs/img)
#
# Like scripts/visual-check.sh, this runs the GUI in a nested headless sway with
# its own D-Bus session, runtime dir and temp HOME, so nothing touches the
# user's session or ~/.config/zeshicast. On top of the visual-check seed data it
# starts a private PipeWire + WirePlumber with the ALSA/Bluetooth monitors off
# and three null devices (so Audio shows real controls without touching the
# real sound card), and an mpv instance with the MPRIS plugin and no audio
# output (so Media shows a playing track with cover art).
#
# Each frame is cropped to the 900px palette window. Dark theme, plus a light
# Dashboard for the theme comparison.
#
# Environment:
#   ZESHICAST_BIN    path to zeshicast-gtk (default: target/debug/zeshicast-gtk)
#   README_ONLY      space-separated views to capture (dark only), for quick checks
#   ZESHICAST_GTK_CONFIG  a GTK 4 config dir (e.g. ~/.config/gtk-4.0) whose
#                    gtk.css and settings.ini are copied into the temp HOME,
#                    to see the launcher with a desktop's own theme colours
#   README_RENDERER  wlroots renderer: pixman (default) or gles2 (GPU; set
#                    WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128 if needed)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NEEDED_TOOLS=(sway grim wtype wl-copy notify-send fc-cache dbus-daemon pipewire wireplumber
  pw-cli wpctl mpv ffmpeg magick)
missing=()
for tool in "${NEEDED_TOOLS[@]}"; do
  command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
if [ "${#missing[@]}" -gt 0 ]; then
  if [ "${ZESHICAST_README_WRAPPED:-0}" != "1" ] && command -v nix >/dev/null 2>&1; then
    MPRIS_SO="$(nix build --no-link --print-out-paths nixpkgs#mpvScripts.mpris)/share/mpv/scripts/mpris.so"
    exec nix shell nixpkgs#sway nixpkgs#grim nixpkgs#wtype nixpkgs#wl-clipboard \
      nixpkgs#libnotify nixpkgs#dbus nixpkgs#fontconfig nixpkgs#pipewire nixpkgs#wireplumber \
      nixpkgs#mpv-unwrapped nixpkgs#ffmpeg nixpkgs#imagemagick \
      --command env ZESHICAST_README_WRAPPED=1 MPRIS_SO="$MPRIS_SO" "${BASH_SOURCE[0]}" "$@"
  fi
  echo "readme-shots: missing tools: ${missing[*]}" >&2
  exit 1
fi
: "${MPRIS_SO:?set MPRIS_SO to the mpv-mpris plugin (mpris.so)}"

# Own PID namespace with its own /proc: System monitor then lists the capture
# session's processes, not the ones running on this machine.
if [ "${ZESHICAST_README_NS:-0}" != "1" ] && command -v unshare >/dev/null 2>&1; then
  exec unshare --user --map-current-user --pid --fork --mount-proc \
    env ZESHICAST_README_NS=1 "${BASH_SOURCE[0]}" "$@"
fi

BIN="${ZESHICAST_BIN:-$ROOT_DIR/target/debug/zeshicast-gtk}"
[ -x "$BIN" ] || { echo "readme-shots: binary not found: $BIN" >&2; exit 1; }
OUT="${1:-$ROOT_DIR/docs/img}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

# The palette is 900px wide, centred on the 1600x1000 output.
CROP="900x760+350+120"

# A run that fails halfway (set -e) still removes its temp dirs and stops the
# D-Bus daemon; the nested session's own children are stopped by the
# subshell's trap (and by the PID namespace, when unshare is available).
CLEANUP_DIRS=()
CLEANUP_PIDS=()
cleanup() {
  [ "${#CLEANUP_PIDS[@]}" -eq 0 ] || kill "${CLEANUP_PIDS[@]}" 2>/dev/null || true
  [ "${#CLEANUP_DIRS[@]}" -eq 0 ] || rm -rf "${CLEANUP_DIRS[@]}"
}
trap cleanup EXIT

capture() {
  local THEME="$1"; shift
  local RUN_DIR TH RUNTIME RAW
  RUN_DIR="$(mktemp -d /tmp/zr-XXXXXX)"
  TH="$(mktemp -d /tmp/zrh-XXXXXX)"
  CLEANUP_DIRS+=("$RUN_DIR" "$TH")
  RUNTIME="$RUN_DIR/runtime"
  RAW="$RUN_DIR/raw"
  mkdir -p -m 0700 "$RUNTIME"
  mkdir -p "$RAW" "$TH/.config/zeshicast" "$TH/.config/wireplumber/wireplumber.conf.d" \
    "$TH/.local/share/fonts/zeshicast" "$TH/.cache" "$TH/.local/state" "$TH/Music"

  cp "$ROOT_DIR"/src/resources/fonts/*.ttf "$TH/.local/share/fonts/zeshicast/"
  printf 'ui_theme = "%s"\n' "$THEME" > "$TH/.config/zeshicast/preferences.toml"
  if [ -n "${ZESHICAST_GTK_CONFIG:-}" ]; then
    mkdir -p "$TH/.config/gtk-4.0"
    for f in gtk.css settings.ini; do
      if [ -e "$ZESHICAST_GTK_CONFIG/$f" ]; then cp -L "$ZESHICAST_GTK_CONFIG/$f" "$TH/.config/gtk-4.0/$f"; fi
    done
  fi
  cat > "$TH/.config/zeshicast/snippets.txt" <<'EOD'
Signature | email = Best regards, Alex
Rust test | rust,test = #[test] fn it_works() { assert_eq!(2 + 2, 4); }
Shell strict mode | shell = set -euo pipefail
Standup notes | work = Yesterday: / Today: / Blockers:
EOD
  # No hardware: only the null devices created below.
  cat > "$TH/.config/wireplumber/wireplumber.conf.d/90-no-hardware.conf" <<'EOC'
wireplumber.profiles = {
  main = {
    monitor.alsa = disabled
    monitor.alsa-midi = disabled
    monitor.bluez = disabled
    monitor.bluez.midi = disabled
    monitor.v4l2 = disabled
    monitor.libcamera = disabled
  }
}
EOC
  # Network data is the user's (real SSIDs nearby, real addresses), so the
  # nested session gets no system bus (NetworkManager falls back to nmcli) and
  # canned `nmcli` / `ip` on PATH.
  mkdir -p "$TH/bin"
  cat > "$TH/bin/nmcli" <<'EOS'
#!/bin/sh
case "$*" in
  *"dev wifi list"*) printf ' :Home-5G:92:WPA2\n :Office:64:WPA2 802.1X\n :Cafe Guest:41:\n' ;;
  *"connection show --active"*) printf 'Wired connection 1:802-3-ethernet\n' ;;
  *"connection show"*) printf 'Wired connection 1:802-3-ethernet\nHome-5G:802-11-wireless\n' ;;
esac
exit 0
EOS
  cat > "$TH/bin/ip" <<'EOS'
#!/bin/sh
case "$*" in
  *"-4 addr show"*) printf '1: lo    inet 127.0.0.1/8 scope host lo\n2: eno1    inet 10.0.0.24/24 brd 10.0.0.255 scope global eno1\n' ;;
esac
exit 0
EOS
  chmod +x "$TH/bin/nmcli" "$TH/bin/ip"

  # A generated tone with tags; the cover sits beside it so mpv-mpris reports
  # a file:// artUrl (embedded art would be a data: URL).
  magick -size 600x600 gradient:'#24324a'-'#c8734a' -swirl 120 "$TH/Music/cover.png"
  ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=196:duration=272" -c:a libmp3lame -q:a 7 \
    -metadata title="Northern Lights" -metadata artist="Aurora Field" \
    -metadata album="Quiet Hours" "$TH/Music/track.mp3"

  dbus-daemon --session --address="unix:path=$RUNTIME/bus" --nofork --nopidfile \
    >"$RUN_DIR/dbus.log" 2>&1 &
  local DBUSPID=$!
  CLEANUP_PIDS+=("$DBUSPID")
  cat > "$RUNTIME/sway.conf" <<'EOC'
output HEADLESS-1 resolution 1600x1000 bg #5f6f80 solid_color
default_border none
EOC

  (
    # Stop pipewire, mpv, sway and the daemon however this subshell ends.
    trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
    unset WAYLAND_DISPLAY NIRI_SOCKET SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE DISPLAY PIPEWIRE_REMOTE
    export XDG_RUNTIME_DIR="$RUNTIME"
    export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER="${README_RENDERER:-pixman}"
    export HOME="$TH" XDG_CONFIG_HOME="$TH/.config" XDG_DATA_HOME="$TH/.local/share"
    export XDG_CACHE_HOME="$TH/.cache" XDG_STATE_HOME="$TH/.local/state"
    export DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME/bus"
    export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$RUNTIME/no-system-bus"
    export PATH="$TH/bin:$PATH"
    unset GTK_THEME
    fc-cache -f "$TH/.local/share/fonts" >/dev/null 2>&1

    pipewire >"$RUN_DIR/pipewire.log" 2>&1 &
    sleep 1
    wireplumber >"$RUN_DIR/wireplumber.log" 2>&1 &
    sleep 1.5
    node() { pw-cli create-node adapter "{ factory.name=support.null-audio-sink object.linger=true $1 }" >/dev/null; }
    node 'node.name=speakers node.description="Built-in speakers" media.class=Audio/Sink audio.position=[FL FR]'
    node 'node.name=headphones node.description="USB headphones" media.class=Audio/Sink audio.position=[FL FR]'
    # Audio/Source/Virtual: WirePlumber will not make a plain null Audio/Source the default.
    node 'node.name=mic node.description="Headset microphone" media.class=Audio/Source/Virtual priority.session=2000 audio.position=[FL FR]'
    sleep 1
    wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.62 || true
    mic="$(wpctl status | awk '/Headset microphone/ { for (i = 1; i <= NF; i++) if ($i ~ /^[0-9]+\.$/) { sub(/\./, "", $i); print $i; exit } }')"
    [ -n "$mic" ] && wpctl set-default "$mic"
    wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.80 || true

    (cd "$TH/Music" && mpv --no-config --ao=null --vo=null --loop-file=inf \
      --script="$MPRIS_SO" --start=83 track.mp3 >"$RUN_DIR/mpv.log" 2>&1) &

    sway -c "$RUNTIME/sway.conf" >"$RUN_DIR/sway.log" 2>&1 &
    for _ in $(seq 50); do [ -S "$RUNTIME/wayland-1" ] && break; sleep 0.2; done
    export WAYLAND_DISPLAY=wayland-1
    # The app asks the compositor for the workspace (window grid footer).
    SWAYSOCK="$(ls "$RUNTIME"/sway-ipc.*.sock 2>/dev/null | head -n1)"
    export SWAYSOCK

    "$BIN" --daemon >"$RUN_DIR/daemon.log" 2>&1 &
    local DPID=$!
    sleep 5

    shot() { sleep "${2:-1.5}"; grim "$RAW/$1.png"; }
    ty() { wtype -s 350 -d 25 "$1"; sleep 0.5; }
    key() { wtype -s 300 "$@"; sleep 0.5; }
    clr() { wtype -s 300 -M ctrl -k a -m ctrl; sleep 0.2; wtype -s 200 -k BackSpace; sleep 0.4; }

    wl-copy "https://github.com/zeshi09/zeshicast"; sleep 1.5
    wl-copy 'fn main() { println!("hello from the clipboard"); }'; sleep 1.5
    wl-copy "Meeting moved to 15:30, room 4B"; sleep 1.5
    for _ in 1 2 3 4 5; do
      notify-send -u critical -a "Power" "Battery low" "9% left. Plug in the charger." 2>/dev/null && break
      sleep 1
    done
    notify-send -a "Firefox" "Download complete" "release-notes.pdf (2.3 MB)" 2>/dev/null || true
    notify-send -a "Calendar" "Standup in 10 minutes" "Daily sync, room 4B" 2>/dev/null || true
    notify-send -a "Telegram" "Alex" "Pushed the fix, CI is green" 2>/dev/null || true
    sleep 7

    for view in "$@"; do
      case "$view" in
        search)
          "$BIN" --toggle; sleep 1.5; ty "fi"; shot search; clr; key -k Escape ;;
        actions)
          "$BIN" --toggle; sleep 1.5; ty "firefox"; key -M ctrl -k k -m ctrl; shot actions
          key -k Escape; clr; key -k Escape ;;
        grid)
          "$BIN" --toggle; sleep 1.5; ty "window grid"; key -k Return; shot grid; key -k Escape; clr; key -k Escape ;;
        preferences)
          "$BIN" --toggle; sleep 1.5; key -M ctrl -k comma -m ctrl; shot preferences; key -k Escape; key -k Escape ;;
        *)
          # Esc twice: back to root, then hide, so the next --toggle shows it.
          "$BIN" --view "$view"; shot "$view" 2.5; key -k Escape; key -k Escape ;;
      esac
    done
    "$BIN" --quit; sleep 0.5
    kill "$DPID" 2>/dev/null || true
    kill $(jobs -p) 2>/dev/null || true
    wait 2>/dev/null || true
  )
  kill "$DBUSPID" 2>/dev/null || true

  local errors
  errors="$(grep -c "Theme parser error" "$RUN_DIR/daemon.log" || true)"
  for png in "$RAW"/*.png; do
    # No frames at all: the glob stays literal; report 0 frames below.
    [ -e "$png" ] || continue
    local name
    name="$(basename "$png" .png)"
    [ "$THEME" = dark ] || name="$name-light"
    magick "$png" -crop "$CROP" +repage "$OUT/$name.png"
  done
  echo "$THEME: $(find "$RAW" -name '*.png' | wc -l) frames -> $OUT (theme parser errors: $errors)"
  rm -rf "$RUN_DIR" "$TH"
  [ "$errors" -eq 0 ]
}

capture dark ${README_ONLY:-search actions dashboard media audio notifications network clipboard system grid preferences}
[ -n "${README_ONLY:-}" ] || capture light dashboard
