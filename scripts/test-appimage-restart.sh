#!/bin/sh
# Exercise GTK restart in a private D-Bus session on the current test display.
set -eu
[ "$#" = 2 ] || { echo "Usage: $0 IMAGE.AppImage extract|fuse" >&2; exit 2; }
case "$2" in extract|fuse) ;; *) exit 2 ;; esac
image=$(realpath "$1")
test -f "$image"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config" GTK_A11Y=none
mkdir -p "$XDG_CONFIG_HOME/rdp-manager"
echo beta >"$XDG_CONFIG_HOME/rdp-manager/update-channel"
unset APPIMAGE_EXTRACT_AND_RUN APPDIR APPIMAGE
cd "$work"
dbus-run-session -- sh -eu -s -- "$image" "$2" <<'TEST'
image=$1
mode=$2
app=io.github.rdpmanager.RdpManager
object=/io/github/rdpmanager/RdpManager
owner() {
    busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus GetConnectionUnixProcessID s "$app" 2>/dev/null | cut -d' ' -f2
}
wait_ready() {
    for attempt in $(seq 1 150); do
        pid=$(owner)
        if [ -n "$pid" ] && [ -r "/proc/$pid/environ" ]; then
            dir=$(tr '\0' '\n' <"/proc/$pid/environ" | sed -n 's/^APPDIR=//p')
            # FUSE may reuse the PID, extraction may reuse the content-addressed path.
            if [ -d "$dir" ] && [ "$pid:$dir" != "$1" ] &&
                busctl --user call "$app" "$object" org.gtk.Actions Describe s update-channel 2>/dev/null | grep -q beta; then
                if mountpoint -q "$dir"; then actual=fuse; else actual=extract; fi
                [ "$actual" = "$mode" ] || { echo "Expected $mode, got $actual" >&2; exit 1; }
                return
            fi
        fi
        sleep 0.2
    done
    tail -20 client.log >&2
    exit 1
}
install -m 755 "$image" "./Client Test.AppImage"
if [ "$mode" = extract ]; then set -- --appimage-extract-and-run; else set --; fi
"./Client Test.AppImage" "$@" >client.log 2>&1 &
launcher=$!
cleanup() {
    pid=$(owner)
    if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    kill "$launcher" 2>/dev/null || true
    wait "$launcher" 2>/dev/null || true
}
trap cleanup EXIT
wait_ready ""
old="$pid:$dir"
install -m 755 "$image" download
mv download "./Client Test.AppImage"
busctl --user call "$app" "$object" org.gtk.Actions Activate 'sava{sv}' restart-after-update 0 0
wait_ready "$old"
test -s "$XDG_DATA_HOME/rdp-manager/profiles.sqlite3"
echo "PASS restart $mode"
TEST
