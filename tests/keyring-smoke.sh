#!/bin/sh
# Run inside a disposable installed root as the dedicated keyring-smoke user.
set -eu
[ "$(id -un)" = keyring-smoke ]

start_service() {
	gdbus call --session --timeout 15 --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
		--method org.freedesktop.DBus.StartServiceByName org.freedesktop.secrets 0
}

case "${1:-}" in
	owner)
		state=$2
		start_service
		printf '%s' test-value | secret-tool store --label='UFLinux test item' service uflinux-smoke
		touch "$state/ready"
		while [ ! -f "$state/logout" ]; do sleep 0.1; done
		exit
		;;
	contender)
		if start_service 2>"$2/contender-error"; then exit 1; fi
		grep -q 'org.freedesktop.DBus.Error.Spawn.ChildExited' "$2/contender-error"
		exit
		;;
	relogin)
		start_service
		[ "$(secret-tool lookup service uflinux-smoke)" = test-value ]
		secret-tool clear service uflinux-smoke
		exit
		;;
esac

XDG_RUNTIME_DIR="/run/user/$(id -u)"
state=$(mktemp -d "$XDG_RUNTIME_DIR/test.XXXXXX")
XDG_DATA_HOME="$state/data"
export XDG_RUNTIME_DIR XDG_DATA_HOME
desktop=
helper=
cleanup() {
	touch "$state/logout"
	if [ -n "$desktop" ]; then wait "$desktop" || :; fi
	if [ -n "$helper" ]; then kill "$helper" 2>/dev/null || :; fi
	rm -rf "$state"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

printf '%s' 'test-login-password' | /usr/libexec/oo7-daemon-login &
helper=$!
timeout 50 dbus-run-session -- sh "$0" owner "$state" &
desktop=$!
for _ in $(seq 1 200); do
	[ ! -f "$state/ready" ] || break
	kill -0 "$desktop"
	sleep 0.1
done
[ -f "$state/ready" ]
wait "$helper"
helper=
timeout 20 dbus-run-session -- sh "$0" contender "$state"
touch "$state/logout"
wait "$desktop"
desktop=
flock --wait 10 "$XDG_RUNTIME_DIR/uflinux-oo7.lock" true

printf '%s' 'test-login-password' | /usr/libexec/oo7-daemon-login &
helper=$!
timeout 20 dbus-run-session -- sh "$0" relogin
wait "$helper"
helper=
