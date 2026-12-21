#!/usr/bin/env bash
# Visual check harness for zeshicast (R0.1, from the 2026-12-15 review).
#
#   scripts/visual-check.sh [dark|light] <out-dir>
#
# Runs the GUI in a nested headless sway with its own D-Bus session, runtime
# dir and temp HOME, seeds clipboard / notifications / snippets, and takes the
# same 18 screenshots as review/shots2-*. With no theme argument both themes
# are captured into <out-dir>/{dark,light}/ (the layout contrast-check.py
# expects). Screenshots are a side effect for manual comparison; the script
# exits non-zero only on a "Theme parser error" in the daemon log.
#
# Environment:
#   ZESHICAST_BIN   path to zeshicast-gtk (default: target/debug/zeshicast-gtk)
#   ZESHICAST_GTK_CONFIG  a GTK 4 config dir (e.g. ~/.config/gtk-4.0) whose
#                    gtk.css and settings.ini are copied into the temp HOME,
#                    to see the launcher with a desktop's own theme colours
#   ZESHICAST_VISUAL_WRAPPED=1  set internally when re-execing through nix shell
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NEEDED_TOOLS=(sway grim wtype wl-copy notify-send fc-cache dbus-daemon)
missing=()
for tool in "${NEEDED_TOOLS[@]}"; do
  command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
if [ "${#missing[@]}" -gt 0 ]; then
  if [ "${ZESHICAST_VISUAL_WRAPPED:-0}" != "1" ] && command -v nix >/dev/null 2>&1; then
    exec nix shell nixpkgs#sway nixpkgs#grim nixpkgs#wtype nixpkgs#wl-clipboard \
      nixpkgs#libnotify nixpkgs#dbus nixpkgs#fontconfig \
      --command env ZESHICAST_VISUAL_WRAPPED=1 "${BASH_SOURCE[0]}" "$@"
  fi
  echo "visual-check: missing tools: ${missing[*]}" >&2
  exit 1
fi

BIN="${ZESHICAST_BIN:-$ROOT_DIR/target/debug/zeshicast-gtk}"
if [ ! -x "$BIN" ]; then
  echo "visual-check: binary not found: $BIN" >&2
  exit 1
fi

usage() {
  echo "usage: scripts/visual-check.sh [dark|light] <out-dir>" >&2
  exit 2
}

THEME_ARG=""
OUT=""
case "$#" in
  1) OUT="$1" ;;
  2) THEME_ARG="$1"; OUT="$2" ;;
  *) usage ;;
esac
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
if [ -n "$THEME_ARG" ]; then
  case "$THEME_ARG" in
    dark|light) THEMES=("$THEME_ARG") ;;
    *) usage ;;
  esac
else
  THEMES=(dark light)
fi

# An interrupted or failed run still removes its temp dirs and stops its
# D-Bus daemon; the nested session's children are stopped by the subshell's
# trap.
CLEANUP_DIRS=()
CLEANUP_PIDS=()
cleanup() {
  [ "${#CLEANUP_PIDS[@]}" -eq 0 ] || kill "${CLEANUP_PIDS[@]}" 2>/dev/null || true
  [ "${#CLEANUP_DIRS[@]}" -eq 0 ] || rm -rf "${CLEANUP_DIRS[@]}"
}
trap cleanup EXIT

run_theme() {
  local THEME="$1"
  local OUT_T="$OUT/$THEME"
  local RUN_DIR
  RUN_DIR="$(mktemp -d /tmp/zv-XXXXXX)"
  local TH
  TH="$(mktemp -d /tmp/zh-$THEME-XXXXXX)"
  CLEANUP_DIRS+=("$RUN_DIR" "$TH")
  local RUNTIME="$RUN_DIR/runtime"
  mkdir -p -m 0700 "$RUNTIME" "$TH/.config/zeshicast" "$TH/.local/share/fonts/zeshicast" \
    "$TH/.local/share/applications" "$TH/.cache" "$TH/.local/state" "$OUT_T"

  cp "$ROOT_DIR"/src/resources/fonts/*.ttf "$TH/.local/share/fonts/zeshicast/"
  printf 'ui_theme = "%s"\n' "$THEME" > "$TH/.config/zeshicast/preferences.toml"
  if [ -n "${ZESHICAST_GTK_CONFIG:-}" ]; then
    mkdir -p "$TH/.config/gtk-4.0"
    for f in gtk.css settings.ini; do
      if [ -e "$ZESHICAST_GTK_CONFIG/$f" ]; then cp -L "$ZESHICAST_GTK_CONFIG/$f" "$TH/.config/gtk-4.0/$f"; fi
    done
  fi
  cat > "$TH/.local/share/applications/longname.desktop" <<'EOD'
[Desktop Entry]
Type=Application
Name=Zzlong Extraordinarily Verbose Application Name That Keeps Going Well Past Any Reasonable Width For A Launcher Row And Then Some More Words To Be Sure It Overflows
Comment=A subtitle that is also far too long to fit on a single line of a nine hundred pixel wide window so it must be ellipsized somewhere before the category badge on the right hand side
Exec=/bin/true
Icon=does-not-exist
EOD
  cat > "$TH/.config/zeshicast/snippets.txt" <<'EOD'
Signature | email = Best regards, The Zeshicast Team
Rust test | rust,test = #[test] fn it_works() { assert_eq!(2 + 2, 4); }
Shell | shell = set -euo pipefail
Meeting link | work = https://meet.example.com/weekly-sync
EOD

  # Own D-Bus session bus so the notification server and notify-send meet here,
  # not on the user's real bus.
  dbus-daemon --session --address="unix:path=$RUNTIME/bus" --nofork --nopidfile \
    >"$OUT_T/dbus.log" 2>&1 &
  local DBUSPID=$!
  CLEANUP_PIDS+=("$DBUSPID")

  cat > "$RUNTIME/sway.conf" <<'EOC'
output HEADLESS-1 resolution 1600x1000 bg #6a7a8a solid_color
default_border none
EOC

  (
    # Stop sway and the daemon however this subshell ends.
    trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
    unset WAYLAND_DISPLAY NIRI_SOCKET SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE DISPLAY
    export XDG_RUNTIME_DIR="$RUNTIME"
    export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
    export HOME="$TH" XDG_CONFIG_HOME="$TH/.config" XDG_DATA_HOME="$TH/.local/share"
    export XDG_CACHE_HOME="$TH/.cache" XDG_STATE_HOME="$TH/.local/state"
    export DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME/bus"
    unset GTK_THEME
    fc-cache -f "$TH/.local/share/fonts" >/dev/null 2>&1

    sway -c "$RUNTIME/sway.conf" >"$OUT_T/sway.log" 2>&1 &
    local SWAYPID=$!
    for _ in $(seq 50); do
      [ -S "$RUNTIME/wayland-1" ] && break
      sleep 0.2
    done
    export WAYLAND_DISPLAY=wayland-1

    "$BIN" --daemon >"$OUT_T/daemon.log" 2>&1 &
    local DPID=$!
    sleep 5

    shot() { sleep "${2:-1.2}"; grim "$OUT_T/$1.png"; }
    ty() { wtype -s 350 -d 25 "$1"; sleep 0.5; }
    key() { wtype -s 300 "$@"; sleep 0.5; }
    clr() {
      wtype -s 300 -M ctrl -k a -m ctrl; sleep 0.2
      wtype -s 200 -k BackSpace; sleep 0.4
    }

    # Seed clipboard history and notifications.
    wl-copy "plain text clip — hello world"; sleep 0.6
    wl-copy 'fn main() { println!("a rather long line of code that should be ellipsized in the clipboard list because it is long"); }'; sleep 0.6
    wl-copy "https://example.com/some/very/long/path/that/keeps/going/and/going/index.html?query=1"; sleep 0.6
    for _ in 1 2 3 4 5; do
      notify-send -a "Firefox" "Download complete" "design-reference.pdf (2.3 MB)" 2>/dev/null && break
      sleep 1
    done
    notify-send -a "An Application With A Very Long Name Indeed" "A summary line that is long enough that it has to be ellipsized in the history row" "Body text that is also quite long and should be cut off with an ellipsis rather than wrapping onto many lines in the list" 2>/dev/null || true
    notify-send -u critical -a "System" "Disk almost full" "/ has 2% left" 2>/dev/null || true
    shot osd-notification-stack 1.2
    sleep 7

    "$BIN" --toggle; sleep 1.5
    ty "firefox"; shot search-firefox 1
    key -M ctrl -k k -m ctrl; shot actions 1
    key -k Escape
    clr; ty "zzlong"; shot longname 1
    clr; ty "=12*7"; shot calc 1
    clr; ty "zzqqxx"; shot noresults 1
    clr; ty "window grid"; key -k Return; shot grid 1.5
    key -k Escape
    for v in dashboard clipboard notifications system; do
      "$BIN" --view "$v"; shot "view-$v" 2.5
    done
    "$BIN" --view audio; shot view-audio 1.5
    "$BIN" --view media; shot view-media 1.5
    "$BIN" --view network; shot view-network 2
    "$BIN" --view ai; shot view-ai 2
    key -k Escape; sleep 0.5
    key -M ctrl -k comma -m ctrl; shot preferences 1.5
    key -k Escape
    key -M ctrl -k b -m ctrl; shot extensions 1.5
    key -k Escape
    key -M ctrl -k s -m ctrl; shot snippets 1.5
    key -k Escape; key -k Escape
    # The review's 18 frames end at snippets; the toast and volume OSD it
    # also tried were empty in a nested session (no PipeWire) and dropped, so
    # they are not captured here either.
    "$BIN" --quit; sleep 0.5
    kill "$DPID" 2>/dev/null || true
    kill "$SWAYPID" 2>/dev/null || true
    wait 2>/dev/null || true
  )
  kill "$DBUSPID" 2>/dev/null || true

  local errors
  errors="$(grep -c "Theme parser error" "$OUT_T/daemon.log" || true)"
  local warnings
  warnings="$(grep -c "Gtk-WARNING\|Gtk-CRITICAL" "$OUT_T/daemon.log" || true)"
  local shots
  shots="$(find "$OUT_T" -maxdepth 1 -name '*.png' | wc -l)"
  echo "$THEME: $shots screenshots in $OUT_T (theme parser errors: $errors, gtk warnings: $warnings)"
  grep -n "Theme parser\|Gtk-WARNING\|Gtk-CRITICAL" "$OUT_T/daemon.log" | head -40 || true
  rm -rf "$RUN_DIR" "$TH"
  [ "$errors" -eq 0 ]
}

status=0
for theme in "${THEMES[@]}"; do
  run_theme "$theme" || status=1
done
exit "$status"
