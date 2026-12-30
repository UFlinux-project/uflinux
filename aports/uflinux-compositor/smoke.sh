#!/bin/sh
set -eu
runtime=$(mktemp -d)
trap 'rm -rf "$runtime"' EXIT
export XDG_RUNTIME_DIR="$runtime" GSETTINGS_BACKEND=memory
export LIBGL_ALWAYS_SOFTWARE=1 GSK_RENDERER=cairo
export GSETTINGS_SCHEMA_DIR="$PWD/output/data"
glib-compile-schemas "$GSETTINGS_SCHEMA_DIR"
bin=output/src/uflinux-compositor
readelf -d "$bin" >"$runtime/deps"
if grep -E 'NEEDED.*(mutter|clutter|cogl)' "$runtime/deps"; then exit 1; fi
# What one headless session is given to finish. The session does the same work on every
# architecture, but on the two built through qemu-user TCG it does it through an emulator,
# and thirty seconds that leaves room to spare on a machine is spent before the compositor
# has finished starting there. The patience follows the architecture, as it does in
# tests/compositor_control.py, and the window poll below grows with it for the same reason.
case "$(uname -m)" in
	riscv64|ppc64le) session_secs=300; polls=1000 ;;
	*) session_secs=30; polls=100 ;;
esac
export UFLINUX_SMOKE_POLLS="$polls"
headless() {
	timeout "$session_secs" dbus-run-session -- "$bin" --headless --virtual-monitor 1280x720@60 --no-x11 "$@"
}
headless --role=installer -- python3 "$1"
# Exercise GTK's protocol path explicitly, even on the software test renderer.
export XDG_CONFIG_HOME="$runtime/config"
mkdir -p "$XDG_CONFIG_HOME/gtk-4.0"
echo "window.background { background-color: rgba(40,40,40,.84); backdrop-filter: blur(12px); }" > "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
unset UFLINUX_FRAME_SCHEDULER
headless --role=test -- sh -ec '
	test "$UFLINUX_COMPOSITOR" = mutter
	test -n "$UFLINUX_RENDERER"
	test "$UFLINUX_BACKGROUND_EFFECT" = 0
	WAYLAND_DEBUG=client gtk4-demo 2>"$XDG_RUNTIME_DIR/wayland.log" &
	pid=$!
	trap "kill $pid || :" EXIT
	for i in $(seq ${UFLINUX_SMOKE_POLLS:-100}); do
		if gdbus call --session --dest org.uflinux.Compositor1 --object-path /org/uflinux/Compositor1 \
			--method org.uflinux.Compositor1.ListWindows | grep -q "true, false, true, false"; then
			gdbus call --session --dest org.uflinux.Compositor1 --object-path /org/uflinux/Compositor1 \
				--method org.uflinux.Compositor1.ListPointing
			gdbus call --session --dest org.uflinux.Compositor1 --object-path /org/uflinux/Compositor1 \
				--method org.uflinux.Compositor1.Preferences true false 0 200 4 \
				"[[(0, 0, 6000, 12000), (6000, 0, 12000, 12000)]]"
			control() {
				gdbus call --session --dest org.uflinux.Compositor1 --object-path /org/uflinux/Compositor1 \
					--method org.uflinux.Compositor1."$@"
			}
			control Configure "{\"motion\": 1, \"themed\": 1, \"surface\": 3028032, \"accent\": 8962256, \"foreground\": 15593460, \"card\": 4343888, \"link\": 8962256}"
			control Bindings "{}"
			control GetFrameScheduler | grep -q adaptive
			control Configure "{\"frame-scheduler\": 1}"
			control GetFrameScheduler | grep -q mutter
			control Configure "{\"frame-scheduler\": 2}"
			control GetFrameScheduler | grep -q immediate
			control Configure "{\"frame-scheduler\": 3}"
			control GetFrameScheduler | grep -q immediate
			control Configure "{\"frame-scheduler\": 0}"
			control GetFrameScheduler | grep -q adaptive
			control WindowRules "[]"
			control InputProfiles "{}"
			control TestOutput 1024 768
			control TestState | grep -q Meta-1
			control TestOutput 0 0
			control TestState | grep -q Meta-0
			for action in overview overview snap snap show-desktop show-desktop; do
				gdbus call --session --dest org.uflinux.Compositor1 --object-path /org/uflinux/Compositor1 \
					--method org.uflinux.Compositor1.WindowAction 0 "$action"
				sleep .1
			done
			gdbus call --session --dest org.gnome.Shell.Introspect --object-path /org/gnome/Shell/Introspect \
				--method org.gnome.Shell.Introspect.GetWindows | grep -q "app-id"
			grep -q "ext_background_effect_surface_v1.*set_blur_region(wl_region" "$XDG_RUNTIME_DIR/wayland.log"
			exit 0
		fi
		sleep .1
	done
	exit 1'
