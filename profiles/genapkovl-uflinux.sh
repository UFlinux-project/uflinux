#!/bin/sh
set -eu
hostname=${1:?hostname is required}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
mkdir -p "$tmp/etc/apk" "$tmp/etc/runlevels"
printf '%s\n' "$hostname" > "$tmp/etc/hostname"
case "${ARCH:?}" in
	aarch64) serial=ttyAMA0 ;;
	ppc64le) serial=hvc0 ;;
	*) serial=ttyS0 ;;
esac
cat > "$tmp/etc/inittab" <<EOF
::sysinit:/sbin/openrc sysinit
::sysinit:/sbin/openrc boot
::wait:/sbin/openrc default
tty2::respawn:/usr/libexec/uflinux-live-console local tty2 38400 linux
$serial::respawn:/usr/libexec/uflinux-live-console serial $serial 115200 vt100
::ctrlaltdel:/sbin/reboot
::shutdown:/sbin/openrc shutdown
EOF
# The firmware list replaces Alpine's metapackage, which pins the Snapdragon-only
# linux-firmware-qcom; see config/firmware-packages.txt.
# Select the full desktop and browser explicitly. uflinux-live owns the
# installer environment independently of the desktop selection.
{
	printf '%s\n' alpine-base musl musl-utils uflinux-desktop-base uflinux-live uflinux-grub uflinux-install musl-locales musl-locales-lang glib-lang gtk4.0-lang
	printf '%s\n' uflinux-webbrowser
	grep -v '^#' /project/config/firmware-packages.txt
} > "$tmp/etc/apk/world"
# mkimage puts these packages on the ISO. The boot overlay's world also
# needs them so the live installer can run GRUB against the mounted target.
case "$ARCH" in
	x86_64) printf '%s\n' grub-bios grub-efi efibootmgr ;;
	aarch64|riscv64) printf '%s\n' grub-efi efibootmgr ;;
	ppc64le) printf '%s\n' grub-ieee1275 ;;
esac >> "$tmp/etc/apk/world"
printf '%s\n' "v3 ${UFLINUX_REPOSITORY_URL:?}" \
	'https://cdn.alpinelinux.org/v3.25/main' \
	'https://cdn.alpinelinux.org/v3.25/community' > "$tmp/etc/apk/repositories"
# The signed ISO boot repository is discovered by Alpine's initramfs.
# Installed repository URLs are supplied by uflinux-release.
# Each entry is one service and the runlevel it is wanted in, split by expansion rather
# than by word splitting: a service name never carries a space, and splitting on it
# would let one leak into two arguments.
for pair in \
	'devfs sysinit' 'dmesg sysinit' 'udev sysinit' 'udev-trigger sysinit' \
	'udev-settle sysinit' 'hwdrivers sysinit' 'modloop sysinit' \
	'uflinux-splash sysinit' 'uflinux-splash-stop default' 'hwclock boot' 'modules boot' 'sysctl boot' 'hostname boot' \
	'bootmisc boot' 'syslog boot' 'dbus default' 'elogind default' \
	'iwd default' 'connman default' 'uflinux-bluetooth default' 'tlp default' 'uflinux-acpid default' 'uflinux-routes default' \
	'uflinux-live default' 'greetd default' \
	'killprocs shutdown' 'mount-ro shutdown'; do
	mkdir -p "$tmp/etc/runlevels/${pair##* }"
	ln -s "/etc/init.d/${pair%% *}" "$tmp/etc/runlevels/${pair##* }/${pair%% *}"
	if [ "${pair##* }" = default ] && [ "${pair%% *}" != greetd ]; then
		mkdir -p "$tmp/etc/runlevels/tty"
		ln -s "/etc/init.d/${pair%% *}" "$tmp/etc/runlevels/tty/${pair%% *}"
	fi
done
tar --sort=name --mtime="@${SOURCE_DATE_EPOCH:?}" --owner=0 --group=0 --numeric-owner \
	-C "$tmp" -cf - etc | gzip -9n > "$hostname.apkovl.tar.gz"
