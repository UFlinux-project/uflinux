#!/bin/sh
# Runs inside the target Alpine userspace, including under qemu-user.
set -eu
unset UFLINUX_WALLPAPER_RENDERER
if [ "${UFLINUX_TEST_BUS:-}" != 1 ]; then
	exec dbus-run-session -- env UFLINUX_TEST_BUS=1 sh -x "$0"
fi
# Exercise POSIX shared memory under the smoke UID.
python3 - <<'PYSHM'
import mmap
from multiprocessing.shared_memory import SharedMemory

size = 1920 * 1080 * 4
buffer = SharedMemory(create=True, size=size)
try:
    buffer.unlink()
    for offset in range(0, size, mmap.PAGESIZE):
        buffer.buf[offset] = 1
finally:
    buffer.close()
PYSHM
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/preferences" XDG_DATA_HOME="$XDG_RUNTIME_DIR/data" XDG_CACHE_HOME="$XDG_RUNTIME_DIR/cache"
# A session that switches its own display off half way through a check reports a
# click that never arrived. The panel watches the seat on the idle timers of this
# policy, and the default one turns the display off after fifteen minutes with no
# seat input; a check that reads the interface over the accessibility bus injects
# no seat input at all, so an interface leg that takes longer than that on an
# emulated architecture ends with the screen dark and the next pointer press
# swallowed by whatever wakes it. A disposable session is not where the blanking
# policy belongs, and no check of this suite is about it: say "never" for all of
# the timers, which is the value the policy uses for a disabled one.
mkdir -p "$XDG_CONFIG_HOME/uflinux"
printf '%s\n' '{"ac":[0,0,0,0],"battery":[0,0,0,0]}' > "$XDG_CONFIG_HOME/uflinux/idle.json"
export GSK_RENDERER=cairo
# Exercise the default on software rendering, even in the low-memory profile.
export UFLINUX_PREVIEW_LOW_MEMORY=1
# The private session has no input method daemon for the keyboard compose test.
export GTK_IM_MODULE=gtk-im-context-simple
# The Start menu compose test sends dead_acute, which plain US lacks.
export XKB_DEFAULT_LAYOUT=us XKB_DEFAULT_VARIANT=intl
results=/tmp/uflinux-smoke-results
mkdir -p "$results"
pids=""
cleanup() {
	status=$?
	trap - EXIT HUP INT TERM
	if [ "$status" -ne 0 ]; then
		for log in "$results/desktop.log" "$results/compositor.log"; do
			if [ -f "$log" ]; then
				printf '\n--- %s ---\n' "$log" >&2
				tail -80 "$log" >&2 || :
			fi
		done
	fi
	for pid in $pids; do kill "$pid" 2>/dev/null || :; done
	# Under qemu-user the host process name is qemu-*, not the guest daemon
	# name. Restrict cleanup to this session's unique runtime directory.
	python3 - <<'PY'
import os, signal
from pathlib import Path
runtime = ('XDG_RUNTIME_DIR=' + os.environ['XDG_RUNTIME_DIR']).encode()
for process in Path('/proc').glob('[0-9]*'):
    try:
        pid = int(process.name)
        if pid in (os.getpid(), os.getppid()) or process.stat().st_uid != os.getuid():
            continue
        if runtime in (process / 'environ').read_bytes().split(b'\0'):
            os.kill(pid, signal.SIGTERM)
    except (OSError, ValueError):
        pass
PY
	wait 2>/dev/null || :
	rm -rf "$XDG_RUNTIME_DIR"
	exit "$status"
}
trap cleanup EXIT HUP INT TERM
# A resident process that dies is usually reported much later as a client
# timeout, because the client falls back to running its own foreground shell.
# Name the process and show its log at the moment it goes away instead.
alive() {
	if ! kill -0 "$1" 2>/dev/null; then
		echo "$2 exited unexpectedly" >&2
		if [ -n "${3:-}" ] && [ -f "$3" ]; then
			echo "--- $2 log ---" >&2
			tail -40 "$3" >&2
		fi
		exit 1
	fi
}
# How long one visible step of the session is given. The patience follows the
# architecture, as it does in the Python half of this suite: a step that is a
# fraction of a second of desktop is minutes of translation under qemu-user. Only
# the waiting grows, never what is accepted, so a session that cannot do the step
# still fails, merely later.
case "${UFLINUX_TEST_ARCH:-$(uname -m)}" in
    riscv64|ppc64le) session_secs=360 ;;
    *) session_secs=30 ;;
esac
# Opening a popup for the first time builds its whole window tree, which under
# an emulated architecture can keep the shell's main loop from answering for
# several seconds. Ask for the popup, then wait for the shell to report it
# rather than trusting a single status read that may have raced that build.
popup_shown() {
	for _attempt in $(seq 1 30); do
		if uflinux-desktop --status | python3 -c 'import json,sys; assert json.load(sys.stdin)["popup"] == sys.argv[1]' "$1"; then
			return 0
		fi
		sleep 1
	done
	return 1
}
# shellcheck source=aports/uflinux-compositor/headless.sh
. /usr/libexec/uflinux-headless.sh
uflinux_headless_start 1920x1080@60 "$results/compositor.log"
pids="$pids $compositor"
# D-Bus activates a desktop from the environment the session bus saved, not this
# shell's. Without this a desktop that has to activate itself, because the
# resident one is gone or not registered yet, opens with no display and the
# client ends up running a whole second shell in the foreground.
dbus-update-activation-environment WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_CURRENT_DESKTOP XDG_SESSION_TYPE UFLINUX_COMPOSITOR_PID UFLINUX_COMPOSITOR GSK_RENDERER UFLINUX_PREVIEW_LOW_MEMORY XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME
wayland-info > "$results/wayland.txt"
grep -q xdg_wm_base "$results/wayland.txt"
# Start PipeWire before anything can D-Bus-activate the portals.
# The desktop handles ScreenCast, screenshots and global shortcuts.
# Alpine 3.25 removed the pipewire-launcher shim that stood here, so this starts
# what the session's own autostart starts: the server, then the policy, then the
# PulseAudio endpoint.
(umask 077; mkdir -p "$XDG_RUNTIME_DIR/pulse")
{
	/usr/bin/pipewire &
	for _attempt in $(seq 1 30); do
		[ ! -S "$XDG_RUNTIME_DIR/pipewire-0" ] || break
		sleep 0.5
	done
	/usr/bin/wireplumber &
	/usr/bin/pipewire-pulse &
} >"$results/audio.log" 2>&1
for _attempt in $(seq 1 30); do
	pactl info > "$results/pulse.txt" 2>/dev/null && break
	sleep 1
done
if ! pactl info | grep -q 'PipeWire'; then
	# The launcher's own output is the only account of why the server did not
	# come up, and it goes to a file the run would otherwise throw away.
	cat "$results/audio.log" >&2
	ls -l "$XDG_RUNTIME_DIR" >&2
	exit 1
fi
# Establish the virtual audio graph before the resident Pulse client connects.
pactl load-module module-null-sink sink_name=uflinux_test > "$results/audio-module.txt"
for _attempt in $(seq 1 30); do
	if pactl set-default-sink uflinux_test 2> "$results/audio-default-error.txt" &&
		pactl info > "$results/pulse.txt" && grep -Fxq 'Default Sink: uflinux_test' "$results/pulse.txt"; then break; fi
	sleep 1
done
if ! grep -Fxq 'Default Sink: uflinux_test' "$results/pulse.txt"; then
	cat "$results/audio-default-error.txt" "$results/audio.log" >&2
	exit 1
fi
if [ "$(uname -m)" = x86_64 ]; then
    pactl load-module module-remap-source master=uflinux_test.monitor \
        source_name=uflinux_hotkey_input > "$results/mic-module.txt"
    for _attempt in $(seq 1 30); do
        if pactl set-default-source uflinux_hotkey_input &&
            [ "$(pactl get-default-source)" = uflinux_hotkey_input ]; then break; fi
        sleep 1
    done
    [ "$(pactl get-default-source)" = uflinux_hotkey_input ]
fi
mkdir -p /tmp/uflinux-settings-smoke-results
G_MESSAGES_DEBUG=Gdk WAYLAND_DEBUG=client G_DEBUG=fatal-criticals UFLINUX_SETTINGS_BENCH=1 /usr/bin/uflinux-desktop --supervise > "$results/desktop.log" 2>&1 &
supervisor=$!; pids="$pids $supervisor"
desktop_pid() {
	gdbus call --session --timeout 5 --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
		--method org.freedesktop.DBus.GetConnectionUnixProcessID org.uflinux.Settings1 | sed -n 's/^(uint32 \([0-9][0-9]*\),)$/\1/p'
}
for _attempt in $(seq 1 120); do
	panel=$(desktop_pid 2>/dev/null || :)
	if [ -n "$panel" ] && gdbus call --session --timeout 5 --dest org.freedesktop.Notifications \
		--object-path /org/freedesktop/Notifications --method org.freedesktop.Notifications.GetServerInformation \
		> "$results/notifications.txt" 2>/dev/null; then break; fi
	alive "$supervisor" 'Desktop supervisor' "$results/desktop.log"
	sleep 1
done
test -n "$panel"
grep -q 'UFlinux Desktop' "$results/notifications.txt"
# The compositor offers the layer shell to this session's own shell process and to
# nothing else, so the registry that shell itself received is what proves the run
# exercises the surfaces a session really has and not the fallback meant for a
# foreign compositor. Recognising the shell has to survive an emulated architecture.
grep -q zwlr_layer_shell_v1 "$results/desktop.log"
settings_daemon=$panel
# The shell is its own portal backend, so a client that touches a portal starts
# the shell, and a desktop that activates itself inherits the session bus's
# output and environment instead of this run's log and its bench instrumentation.
# Nothing may reach a portal before the resident shell is here, which is why the
# artwork probe, whose GTK4 defaults read activates the portal, runs only now: a
# later activation finds this process and asks it for the name, as in a session.
python3 /project/tests/fonts-smoke.py > "$results/fonts.txt"
python3 /project/tests/artwork-smoke.py > "$results/artwork.txt"
for _attempt in $(seq 1 10); do
	pactl set-sink-volume uflinux_test 50%
	pactl get-sink-volume uflinux_test > "$results/volume.txt"
	grep -q '50%' "$results/volume.txt" && break
	sleep 1
done
grep -q '50%' "$results/volume.txt"
if [ "$(uname -m)" = x86_64 ]; then
    GTK_A11Y=none python3 /project/tests/desktop-hotkeys.py > "$results/hotkeys.txt"
    pactl unload-module "$(cat "$results/mic-module.txt")"
fi
if [ "${UFLINUX_TEST_PORTALS:-}" = 1 ]; then
    gdbus call --session --dest org.freedesktop.portal.Desktop \
        --object-path /org/freedesktop/portal/desktop --timeout 45 \
        --method org.freedesktop.portal.Settings.Read org.freedesktop.appearance color-scheme \
        > "$results/portal-settings.txt"
    gdbus call --session --dest org.freedesktop.portal.Desktop \
        --object-path /org/freedesktop/portal/desktop --timeout 45 \
        --method org.freedesktop.portal.Settings.Read org.gnome.desktop.wm.preferences button-layout \
        > "$results/portal-window-layout.txt"
    grep -Fq "':minimize,maximize,close'" "$results/portal-window-layout.txt"
    gdbus call --session --dest org.freedesktop.portal.Desktop \
        --object-path /org/freedesktop/portal/desktop --timeout 45 \
        --method org.freedesktop.portal.Settings.Read org.freedesktop.appearance button-placement \
        > "$results/portal-button-placement.txt"
    grep -q "'minimize', 'maximize', 'close'" "$results/portal-button-placement.txt"
    # Mission Center answers telemetry over the system bus, and the packaged
    # version ships no activation file, so ask the filesystem rather than the bus
    # who is supposed to answer: where a provider is installed the two reads are
    # required, and where none is, the absence goes into the diagnostics. A
    # release that starts shipping the service turns this into a hard check by
    # itself, and one that stops shipping it is said so rather than guessed at.
    telemetry_provider=
    for directory in /usr/share/dbus-1/system-services /usr/local/share/dbus-1/system-services; do
        if [ -f "$directory/org.uflinux.MissionCenter.Telemetry1.service" ]; then
            telemetry_provider=$directory
        fi
    done
    if [ -n "$telemetry_provider" ]; then
        gdbus call --system --dest org.uflinux.MissionCenter.Telemetry1 \
            --object-path /org/uflinux/MissionCenter/Telemetry1 --timeout 15 \
            --method org.uflinux.MissionCenter.Telemetry1.NetworkTotals \
            > "$results/mission-center-network.txt"
        gdbus call --system --dest org.uflinux.MissionCenter.Telemetry1 \
            --object-path /org/uflinux/MissionCenter/Telemetry1 --timeout 15 \
            --method org.uflinux.MissionCenter.Telemetry1.CpuPower \
            > "$results/mission-center-power.txt"
    else
        {
            printf '%s\n' \
                'No package provides org.uflinux.MissionCenter.Telemetry1 on the system bus.'
            gdbus call --system --dest org.uflinux.MissionCenter.Telemetry1 \
                --object-path /org/uflinux/MissionCenter/Telemetry1 --timeout 15 \
                --method org.uflinux.MissionCenter.Telemetry1.NetworkTotals 2>&1 || :
        } > "$results/mission-center-telemetry.txt"
    fi
    # Wait until xdg-desktop-portal discovers the UFLinux ScreenCast backend.
    screencast_ready=0
    for _attempt in $(seq 1 30); do
        if gdbus call --session --dest org.freedesktop.portal.Desktop \
            --object-path /org/freedesktop/portal/desktop --timeout 45 \
            --method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.ScreenCast version \
            > "$results/portal-screencast.txt" 2>&1; then screencast_ready=1; break; fi
        sleep 1
    done
    if [ "$screencast_ready" != 1 ]; then
        cat "$results/portal-screencast.txt" >&2
        echo 'ScreenCast portal interface was never exported' >&2
        exit 1
    fi
    gdbus call --session --dest org.freedesktop.DBus \
        --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner \
        org.freedesktop.impl.portal.desktop.uflinux | grep -q true
    gdbus call --session --dest org.freedesktop.DBus \
        --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner \
        org.freedesktop.impl.portal.desktop.gnome | grep -q false
    python3 /project/tests/desktop-picker-protocol.py
fi
ptyxis --standalone --title=UFLinux-Smoke -x 'sleep 600' > "$results/ptyxis.log" 2>&1 &
terminal=$!; pids="$pids $terminal"
for _attempt in $(seq 1 60); do
	python3 "$(dirname "$0")/compositor_control.py" windows > "$results/toplevels.txt"
	grep -q org.gnome.Ptyxis "$results/toplevels.txt" && break
	sleep 1
done
grep -q org.gnome.Ptyxis "$results/toplevels.txt"
python3 "$(dirname "$0")/compositor_control.py" minimize org.gnome.Ptyxis
python3 "$(dirname "$0")/compositor_control.py" focus org.gnome.Ptyxis
if [ "$(uname -m)" = x86_64 ]; then
    python3 /project/tests/desktop-tiling.py
    python3 /project/tests/desktop-layouts.py
fi
sleep 3
alive "$panel" 'Resident desktop' "$results/desktop.log"
kill -0 "$terminal"
# The shell draws the wallpaper itself, so the desktop being alive is only half
# of it: the appearance the service published has to be on the output. Which of
# the two supported drawing paths put it there is asserted on the architectures
# that compile natively, because there it is what they run. On an architecture
# compiled through qemu-user TCG the frame has to cross an emulator to reach a
# software-rendered compositor, and whether it arrives inside the shell's
# deadline is a property of a loaded emulator, not of the session being tested,
# so either path is accepted there. The published appearance itself, file, fit
# and the absence of a failure, is checked in full everywhere.
case "${UFLINUX_TEST_ARCH:-$(uname -m)}" in
    ppc64le|riscv64) expected_renderer=any ;;
    *) expected_renderer=mutter ;;
esac
if [ "$expected_renderer" != mutter ]; then
    echo "Wallpaper drawing path not pinned: the compositor handoff crosses an emulator on ${UFLINUX_TEST_ARCH:-$(uname -m)}." >&2
fi
background_ready=0
for _attempt in $(seq 1 60); do
	alive "$panel" 'Resident desktop' "$results/desktop.log"
	if uflinux-desktop --status | python3 -c 'import json,sys; b=json.load(sys.stdin).get("background") or {}; entry=next((e for e in b.get("outputs",[]) if e["output"]=="Meta-0"),{}); sys.exit(0 if entry.get("file")=="/usr/share/backgrounds/uflinux/Dark_Ivy.jpg" and entry.get("fit")=="fill" and (sys.argv[1] == "any" or entry.get("renderer") == sys.argv[1]) and not b.get("failed") else 1)' "$expected_renderer"; then
		background_ready=1
		break
	fi
	sleep 1
done
if [ "$background_ready" != 1 ]; then
	uflinux-desktop --status > "$results/background.json"
	cat "$results/background.json" "$results/desktop.log" >&2
	exit 1
fi
notify-send --expire-time=3000 UFLinux 'Desktop validation passed'
python3 /project/tests/desktop-notifications-protocol.py
for menu_name in network sound power; do
    alive "$panel" 'Resident desktop' "$results/desktop.log"
    uflinux-desktop --panel "$menu_name" --output Meta-0
    popup_shown "$menu_name"
    uflinux-desktop --hide
done
# GTK reuses the Start menu's wl_surface after hiding it. Exercise the
# second layer assignment even on architectures without the hotkey test.
for _opening in 1 2; do
    alive "$panel" 'Resident desktop' "$results/desktop.log"
    timeout "$session_secs" uflinux-desktop --start-menu --output Meta-0
    popup_shown start
    uflinux-desktop --hide
done
alive "$panel" 'Resident desktop' "$results/desktop.log"
UFLINUX_DESKTOP_PID=$panel UFLINUX_DESKTOP_LOG=$results/desktop.log \
    UFLINUX_SETTINGS_DAEMON_PID=$settings_daemon sh /project/tests/settings-smoke.sh
panel=$(desktop_pid)
if grep -Eiq 'panicked at|thread.*panicked|CRITICAL|assertion.*failed' "$results/desktop.log"; then
    cat "$results/desktop.log" >&2
    exit 1
fi
python3 "$(dirname "$0")/compositor_control.py" screenshot "$results/desktop.png"
ps -o pid,rss,args -p "$compositor","$panel","$terminal" > "$results/memory.txt"
if [ "${UFLINUX_TEST_PORTALS:-0}" = 1 ]; then
    # The final ScreenCast case locks this disposable compositor.
    if ! python3 /project/tests/desktop-screencast-protocol.py > "$results/portal-stream.txt" 2>&1; then
        cat "$results/portal-stream.txt" >&2
        exit 1
    fi
fi
printf '%s\n' 'headless compositor, configuration, panel, terminal, toplevel controls, missing battery, audio volume changes and the notification service passed' > "$results/result.txt"
