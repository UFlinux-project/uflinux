#!/bin/sh
set -eu
listing=$(mktemp)
trap 'rm -f "$listing"' EXIT
"$1" -dc "$2" | cpio -it | sed 's|^\./||' > "$listing"
# Stock Alpine init also has an /init. Verify the actual entry point.
"$1" -dc "$2" | cpio -i --to-stdout init ./init 2>/dev/null | grep -q 'uflinux-initramfs-splash prepare' || {
    echo "$2 missing UFlinux init wrapper" >&2; exit 1
}
for file in init usr/share/mkinitfs/initramfs-init usr/libexec/uflinux-initramfs-splash usr/libexec/uflinux-bootsplash \
    usr/bin/plymouth usr/sbin/plymouthd usr/lib/plymouth/two-step.so \
    usr/lib/plymouth/uflinux-two-step.so usr/share/plymouth/themes/uflinux-boot/uflinux-boot.plymouth \
    usr/lib/plymouth/renderers/drm.so usr/lib/plymouth/renderers/frame-buffer.so \
    etc/plymouth/plymouthd.conf usr/share/plymouth/themes/uflinux/uflinux.plymouth \
    usr/share/plymouth/themes/uflinux/bgrt-fallback.png \
    usr/share/plymouth/themes/uflinux/watermark.png; do
    grep -Fxq "$file" "$listing" || { echo "$2 missing $file" >&2; exit 1; }
done
for i in $(seq 1 24); do
    frame=$(printf 'usr/share/plymouth/themes/uflinux/throbber-%04d.png' "$i")
    grep -Fxq "$frame" "$listing" || { echo "$2 missing $frame" >&2; exit 1; }
done
if [ "${3:-}" = thin ]; then
    for file in lvm pdata_tools thin_check; do
        grep -Eq "^(usr/)?sbin/$file$" "$listing" || { echo "$2 missing $file" >&2; exit 1; }
    done
fi
