#!/bin/sh
# The compositor watches its primary client and exits normally to flush counters.
set -eu
runtime=$(mktemp -d)
trap 'rm -rf "$runtime"' EXIT
unset DISPLAY WAYLAND_SOCKET WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
export HOME="$runtime" XDG_RUNTIME_DIR="$runtime" XDG_SESSION_TYPE=wayland
export XDG_CONFIG_HOME="$runtime/config" XDG_CACHE_HOME="$runtime/cache"
export GSETTINGS_SCHEMA_DIR="$PWD/output/data" GSETTINGS_BACKEND=memory
export LIBGL_ALWAYS_SOFTWARE=1 LP_NUM_THREADS=2 GSK_RENDERER=cairo GTK_A11Y=none

session() {
	timeout -k 5 60 dbus-run-session -- "$1" --headless --virtual-monitor 1280x720@60 \
		--no-x11 --role="$2" -- python3 "$3"
}
session "$1" installer "$2/check-keymap.py"
session "$1" test "$2/pgo-train.py"
