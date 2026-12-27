# shellcheck shell=sh disable=SC2034,SC3043
# These variables are consumed by the upstream mkimage plugin loader.
profile_uflinux() {
	profile_standard
	# Retain upstream boot support, but keep competing network/clock stacks and
	# the firmware metapackage off media: profile_standard asks for the whole
	# collection, which pins the Snapdragon-only linux-firmware-qcom.
	local selected="" package
	for package in $apks; do
		case "$package" in chrony|openntpd|dhcpcd|wpa_supplicant|network-extras|tiny-cloud-alpine|linux-lts|linux-firmware|linux-firmware-none) ;; *) selected="$selected $package" ;; esac
	done
	apks="$selected"
	title="UFLinux"
	desc="Minimal Alpine live desktop with UFlinux Compositor and the UFLinux desktop shell"
	image_name="uflinux"
	profile_abbrev="uflinux"
	hostname="uflinux"
	output_filename="uflinux-${RELEASE}-${ARCH}.iso"
	apkovl="/project/profiles/genapkovl-uflinux.sh"
	# Keep profile_standard's architecture-specific console and boot configuration.
	kernel_flavors="${UFLINUX_KERNEL_FLAVOR:?}"
	kernel_addons=""
	initfs_features="$initfs_features kms xfs uflinux-plymouth"
	if [ "${UFLINUX_COMPRESSED_LIVE:-1}" = 1 ]; then
		initfs_features="$initfs_features squashfs uflinux-overlay"
	fi
	# Alpine's firmware metapackage pins every vendor, so the list that keeps the
	# Snapdragon-only blobs off the release ISO is shared with the profile.
	initfs_cmdline="$initfs_cmdline rootflags=mode=0755,size=75%"
	# Keep kernel output quiet after GRUB boots the standard entry.
	kernel_cmdline="$kernel_cmdline quiet"
	modloop_addons="$modloop_addons uflinux-initramfs"
	apks="$apks apk-tools libapk apk-tools-static musl musl-utils uflinux uflinux-ananicy uflinux-live uflinux-install uflinux-oobe musl-locales musl-locales-lang glib-lang gtk4.0-lang $(grep -v '^#' /project/config/firmware-packages.txt)
		grub uflinux-grub mkinitfs kmod xfsprogs e2fsprogs dosfstools util-linux vulkan-loader mesa-vulkan-ati mesa-vulkan-swrast"
	# create_image_iso unwraps the kernel as it builds media, and the release
	# kernel is a Zstandard container on every architecture but x86_64. Alpine's
	# standard profile brings gzip, which is why only the x86_64 image worked
	# without this.
	apks="$apks zstd"
	if [ "$kernel_flavors" = lts ]; then apks="$apks linux-lts"; fi
	# The image's browser is the UFLinux web browser, which the apps repository
	# indexes for every target architecture. One name is enough: the ad blocker,
	# the codec filter and the language packs come with it, the first two as its
	# dependencies and the third as an install_if. Keep this in step with
	# browser_packages() in scripts/builder.py.
	apks="$apks uflinux-webbrowser"
	case "$ARCH" in
		x86_64|aarch64|riscv64) apks="$apks efibootmgr" ;;
	esac
	case "$ARCH" in
		x86_64) apks="$apks mesa-vulkan-intel mesa-vulkan-nouveau mesa-vulkan-virtio" ;;
		aarch64) apks="$apks mesa-vulkan-asahi mesa-vulkan-broadcom mesa-vulkan-freedreno mesa-vulkan-imagination mesa-vulkan-intel mesa-vulkan-nouveau mesa-vulkan-panfrost mesa-vulkan-virtio" ;;
	esac
	case "$ARCH" in
		x86_64)

			apks="$apks grub-bios grub-efi amd-ucode intel-ucode"
			initfs_features="$initfs_features uflinux-live-intel"
			modloop_addons="$modloop_addons linux-firmware-i915"
			boot_addons="amd-ucode intel-ucode"
			initrd_ucode="/boot/amd-ucode.img /boot/intel-ucode.img"
			kernel_cmdline="$kernel_cmdline console=ttyS0,115200 console=tty0"
			;;
		ppc64le) apks="$apks grub-ieee1275" ;;
		aarch64) apks="$apks grub-efi"; kernel_cmdline="$kernel_cmdline console=tty0 console=ttyAMA0,115200" ;;
		riscv64) apks="$apks grub-efi"; kernel_cmdline="$kernel_cmdline console=tty0 console=ttyS0,115200" ;;
	esac
}


section_syslinux() { return 0; }
section_syslinux_cfg() { return 0; }
section_grub_efi() { return 0; }
section_grubieee1275() { return 0; }

# Media carries the kernel the way its bootloader loads it, and our kernels are
# compressed containers on every architecture but x86_64. The input is read on
# stdin because mkimage assembles the image root out of links, and zstd refuses a
# symbolic link it is handed as a file name: it warns, writes nothing, and exits
# non-zero, which would otherwise read as a missing decompressor.
unwrap_kernel_container() {
	local kernel="$1" container="" decompressor=""
	case "$(head -c 4 "$kernel" | od -An -tx1 | tr -d ' \n')" in
	28b52ffd) container="$kernel.zst" decompressor="zstd -dcq" ;;
	1f8b*) container="$kernel.gz" decompressor="gzip -dc" ;;
	esac
	[ -n "$container" ] || return 0
	if ! $decompressor < "$kernel" > "$container"; then
		echo ">>> $kernel is a compressed container; $decompressor failed to unpack it" >&2
		rm -f "$container"
		return 1
	fi
	mv "$container" "$kernel"
}

# mkimg.base's default build_apks creates a tar index. All UFLinux media
# carry the Alpine dependencies and our native packages in a single ADB.
build_apks() {
    local media="$DESTDIR/apks" dir="$DESTDIR/apks/$ARCH"
    mkdir -p "$dir"
    apk fetch --root "$APKROOT" --link --recursive --output "$dir" $apks || return 1
    apk --keys-dir "$APKROOT/etc/apk/keys" mkndx --compression zstd:9 \
        --sign-key "$PACKAGER_PRIVKEY" --output "$dir/Packages.adb" "$dir"/*.apk || return 1
    apk --keys-dir "$APKROOT/etc/apk/keys" verify "$dir/Packages.adb" || return 1
    touch "$media/.boot_repository"
}

create_image_iso() {
	local flavor="$kernel_flavors" kernel="$DESTDIR/boot/vmlinuz-$kernel_flavors"
	if [ "$flavor" != lts ]; then
		mkdir -p "$DESTDIR/apks/kernels/$ARCH" || return 1
		cp /image-kernels/"$ARCH"/* "$DESTDIR/apks/kernels/$ARCH/" || return 1
	fi
	# Overlay the verified static client before Alpine runs the offline transaction.
	local overlay
	overlay=$(mktemp -d) || return 1
	mkdir -p "$overlay/sbin"
	cp /opt/uflinux/apk.static "$overlay/sbin/apk" || return 1
	(cd "$overlay" && echo sbin/apk | cpio -o -H newc > "$overlay/client.cpio") || return 1
	zstd -q -c "$overlay/client.cpio" >> "$DESTDIR/boot/initramfs-$flavor" || return 1
	rm -rf "$overlay"
	unwrap_kernel_container "$kernel" || return 1
	case "$ARCH" in
	x86_64 | aarch64)
		# Both boot the kernel from media through GRUB's EFI loader, which only
		# accepts a PE image with an EFI stub.
		if [ "$(head -c 2 "$kernel")" != MZ ]; then
			echo ">>> $kernel is not an EFI binary: GRUB cannot load it" >&2
			return 1
		fi
		;;
	esac
	rm -f "$DESTDIR"/boot/System.map-* "$DESTDIR"/boot/config-*
	mkdir -p "$DESTDIR/boot/grub/themes"
	cp -a /opt/uflinux/defaults/usr/share/uflinux/grub-theme "$DESTDIR/boot/grub/themes/uflinux" || return 1
	[ ! -f /opt/uflinux/memtest86plus ] || cp /opt/uflinux/memtest86plus "$DESTDIR/boot/grub/"
	if [ "$ARCH" = ppc64le ]; then kernel_cmdline="$kernel_cmdline console=hvc0"; fi
	sh -c '. /project/aports/uflinux/uflinux-boot-menu; grub_menu "$@"' sh \
		"/boot/vmlinuz-$flavor" "${initrd_ucode:+$initrd_ucode }/boot/initramfs-$flavor" "" \
		"$initfs_cmdline $kernel_cmdline" /boot/grub live > "$DESTDIR/boot/grub/grub.cfg" || return 1
	if [ "${UFLINUX_COMPRESSED_LIVE:-1}" = 1 ]; then
		APKROOT="$APKROOT" ARCH="$ARCH" sh /project/profiles/compressed-live.sh "$DESTDIR" "$DESTDIR/boot/initramfs-$flavor" || return 1
	fi
	# GRUB 2.14's CHRP template omits the separator between the empty
	# partition field and the filename. Open Firmware then passes a path
	# where GRUB expects a partition number (Alpine grub patch 0012).
	if [ "$ARCH" = ppc64le ]; then
		local chrp=/usr/lib/uflinux/grub/lib/grub/powerpc-ieee1275/bootinfo.txt
		sed -i 's|device;:\\boot|device;:,\\boot|' "$chrp" || return 1
		grep -Fq '&device;:,\boot\grub\powerpc.elf' "$chrp" || return 1
	fi
	# GRUB enables an Apple partition when building x86 EFI media. Switch
	# xorriso back to native commands after the mkisofs arguments.
	set --
	if [ "$ARCH" = x86_64 ]; then
		set -- -- -hfsplus off
	fi
	/usr/lib/uflinux/grub/bin/grub-mkrescue --output "${OUTDIR}/${output_filename}" "$DESTDIR" -follow-links -sysid LINUX -volid "$(gen_volid)" "$@" || return 1
	if [ "$ARCH" = x86_64 ]; then
		local layout
		layout=$(xorriso -indev "${OUTDIR}/${output_filename}" -report_system_area plain) || return 1
		# xorriso prints GPT type GUIDs in on-disk byte order.
		if echo "$layout" | grep -Eq '^System area summary:.* APM|^GPT type GUID .*005346480000aa11aa1100306543ecac'; then
			echo "Unexpected Apple partition on x86_64 installer media" >&2
			return 1
		fi
	fi
	if [ "$ARCH" = ppc64le ]; then
		xorriso -osirrox on -indev "${OUTDIR}/${output_filename}" -extract /ppc/bootinfo.txt /tmp/uflinux-bootinfo.txt || return 1
		cmp "$chrp" /tmp/uflinux-bootinfo.txt || return 1
	fi
}
