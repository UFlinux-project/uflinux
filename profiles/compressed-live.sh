#!/bin/sh
# Keep the signed, complete offline repository on the ISO.
set -eu
media=$1
initrd=$2
work=$(mktemp -d)
# Never compress or recursively remove a tree containing a live mount.
detach() {
	for node in dev proc; do
		target="$work/root/$node"
		if grep -Fq " $target " /proc/self/mountinfo; then
			umount "$target" 2>/dev/null || umount -l "$target" || :
		fi
	done
	awk -v root="$work/root" '
		$5 == root || index($5, root "/") == 1 { print "Unexpected live mount: " $5; busy=1 }
		END { if (!NR || busy) exit 1 }
	' /proc/self/mountinfo >&2
}
cleanup() {
	detach && rm -rf "$work"
}
trap cleanup EXIT
mkdir -p "$work/root/proc" "$work/root/dev"
# An apk that finds no proc and no dev in the root it installs into runs every package
# script in a new mount namespace, which it first has to make its own root mount
# private. A build chroot on a runner inside a user namespace cannot do that, so the
# namespace fails and takes every script with it. Give the new root what mkimage gives
# its own work root and the scripts run in the plain chroot instead.
mount -t proc -o nosuid,noexec,nodev proc "$work/root/proc"
mount -o rbind /dev "$work/root/dev"
tar -xOzf "$media"/*.apkovl.tar.gz etc/apk/world > "$work/world"
# Leave live-only changes and accounts to the normal Alpine boot transaction.
grep -v '^uflinux-live$' "$work/world" > "$work/base"
xargs apk --root "$work/root" --keys-dir "${APKROOT:?}/etc/apk/keys" --initdb --no-network \
    --repositories-file /dev/null --repository "$media/apks/${ARCH:?}/Packages.adb" add < "$work/base"
detach
rm -f "$work/root/etc/machine-id" "$work/root/var/lib/dbus/machine-id"
mksquashfs "$work/root" "$media/desktop.squashfs" -one-file-system -noappend -comp zstd -Xcompression-level 9 -b 256K -no-progress
sum=$(sha256sum "$media/desktop.squashfs")
printf '%s\n' "${sum%% *}" > "$work/desktop.sha256"
# Linux unpacks concatenated initramfs archives. Keep the digest inside the
# boot artifact so substituting a desktop on another attached drive fails.
(cd "$work"; echo desktop.sha256 | cpio -o -H newc > digest.cpio)
zstd -q -c "$work/digest.cpio" >> "$initrd"
