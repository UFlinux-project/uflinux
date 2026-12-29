# Building

Use a disposable Linux VM with Python 3.11+, GNU tar, gzip, coreutils, util-linux,
network access, root privileges, and at least 10 GiB free storage. More space is
useful when retaining several builds. QEMU user emulation and binfmt_misc with the
`F` flag are required for nonnative architectures. CI builds x86_64 and aarch64
on native runners and emulates ppc64le and riscv64.

On the configured Ubuntu runners, install `qemu-user-binfmt binfmt-support` and run:

```sh
python3 scripts/preflight.py --arch ppc64le
```

`config/sources.lock.json` pins minirootfs hashes, commit archive hashes for the
vendored sources (aports, ConnMan, gnome-backgrounds, gpu-screen-recorder and
Mutter), feature choices, and the default source epoch.
Downloaded files are checked again on every reuse. Alpine's official package
repositories remain on the named
stable branch so security revisions can be incorporated. Their resolved package
versions and hashes are recorded; a pinned minirootfs does not freeze those repos.

The `apps` section pins the unified repository URL, public key hashes and architectures.
Image builds verify the signed `Packages.adb` and filter it to application origins.
This keeps the staged OS packages and exact kernel release authoritative during assembly.
The temporary application index is signed using a disposable build key.
Publish new applications before raising minimum desktop dependency versions.
For the oo7 rollout, publish Hylki with its virtual Secret Service dependency
before building the image. Publish the revised Chromium-based UFLinux Web
Browser for x86_64 and aarch64 before assembling the release images.

Kernel packages are fetched from the [kernel releases](https://github.com/UFlinux-project/kernel/releases)
and are not pinned by tag either: a build resolves the newest release and checks
each asset against the SHA-256 digest GitHub publishes with it.
Each flavour publishes two packages, `linux-uflinux-<target>` and
`linux-uflinux-<target>-modules`, and the kernel depends on its own modules by
exact version, so a build stages both: a repository holding only the kernel
cannot satisfy that dependency. The `nvidia` flavour publishes a third package
carrying the open kernel modules, versioned by the driver rather than the kernel,
so its asset name is matched by prefix and its absence is tolerated: a failed
module build costs only that package, and `uflinux-nvidia` then simply fails to
resolve until the kernel repository publishes it. That third package also carries
the gpu-unlock module, the firmware it requests and the `gpu-unlock` mkinitfs
feature, since all three are carved out of the driver and are pointless without
it; they live under `/lib/firmware/gpu-unlock` and `/etc/mkinitfs/features.d`, so
they do not overlap the firmware in `uflinux-nvidia-firmware`.
`config/kernels.json` names the repository, the kernel signing key hash, and
the package target required per architecture, and `scripts/check.py` validates it
offline. `python3 scripts/kernel-release.py` prints what would be selected, and
`UFLINUX_KERNEL_TAG=<tag>` builds one release explicitly, which is how a workflow
run keeps every job on the same kernel.

```sh
export APK_REPOSITORY_URL=https://repo.uflinux.org/apk/v3.25/uflinux
sudo --preserve-env=APK_REPOSITORY_URL bash scripts/build.sh --arch x86_64
```

The default `APK_REPOSITORY_URL` is `https://repo.uflinux.org/apk/v3.25/uflinux`.

`--stage` accepts `bootstrap`, `packages`, `sign`, `image`, `device`, `verify`, or `all`.
With `--device TARGET`, `device` (or `all`) assembles an installed device disk
image instead of an ISO; see [device images](device-images.md).
Stages share `--workdir` (default `.state`) and `--outdir` (default `out`). Download,
APK, Cargo, and compiler caches use `--cache` (default `.cache/build`). A lockfile
change requires a fresh work directory, but verified downloads can be reused.
After each compile the Cargo and compiler caches are made world-readable: abuild
leaves them owned by uid 1000 with mode 640, and the host user that archives or
restores a cache directory cannot read those files otherwise.

### Development ISO with a local kernel

Build the generic target from [the kernel project](https://github.com/UFlinux-project/kernel)
in a fresh output directory. For an x86_64 ISO choose `x86_64` even when testing
in a virtual machine. Both the live system and the offline installer use this
flavour. Save the SHA-256 of `uflinux-build-x86_64.ec.pem.pub` on your trusted
kernel build host. This key verifies the APKs. Module signing is a separate step
in the kernel project.

After `--stage sign`, run the image stage with the same version, work and output
directories. Supply the kernel output directory and the previously recorded
digest. For example, with `KERNEL_KEY_SHA256` set in the calling shell:

```sh
sudo bash scripts/build.sh --arch x86_64 --stage image \
  --local-kernel ../kernel/work/x86_64 \
  --local-kernel-key-sha256 "$KERNEL_KEY_SHA256"
```

The builder checks the key, signatures, package identities and exact dependency
on the matching modules, then signs both packages and their offline index with
the development image key. The import key stays out of the system keyring.
`out/metadata/x86_64/image.json` records the original package hashes and key
digest. The override applies only to development ISOs and cannot be combined
with `--release` or `--device`. Other kernel flavours keep their usual source.

GitHub compiles sixteen portable origins per architecture. These include `connman`,
`gpu-screen-recorder`, `musl`, `uflinux-compositor`, `simp1e-cursors`, `uflinux`,
`uflinux-install`, `uflinux-oobe`, `uflinux-lockscreen`, `uflinux-settings`, `oo7` and `key-rack`, plus
`uflinux-nvidia` on x86_64 only, since the NVIDIA driver is published for that
architecture alone, and `uflinux-rv2-powervr` on riscv64. PR/main builds schedule
seventeen compile jobs on x86_64.
A release tag or a full-matrix manual run schedules one job per architecture and
origin, with at most eight compile jobs running together.
Each origin has its own VM, development signing key, timeout and cache. Heavy Rust
builds and their native clean-rebuild comparisons run independently. Signing and
ISO assembly wait for a complete validated set of APKs. An origin whose published
package set is unchanged is downloaded from the repository instead of recompiled; see
[published package reuse](#published-package-reuse).

For an individual package build, use the same entry point:

```sh
sudo --preserve-env=APK_REPOSITORY_URL bash scripts/build.sh --arch x86_64 \
  --stage packages --package uflinux-settings
sudo --preserve-env=APK_REPOSITORY_URL python3 scripts/reproducibility.py \
  --arch x86_64 --version 0.1.0 --package uflinux-settings
```

Repeat independently for the other origins.
`--package` automatically uses
`.state/ORIGIN` and `.cache/build/ORIGIN`, writing below
`out/package-shards/ARCH/ORIGIN`. Explicit work/cache directory overrides must
remain distinct for concurrent builds. Shards support only `packages`/`bootstrap`
and never receive release keys. The ordinary `--stage all` command retains its
existing sequential local-build behavior.

New desktop images and installations include `uflinux-ananicy`, which bundles
Ananicy C++, the OpenRC service, and both rule sets. The build selects the latest
stable releases of Ananicy C++ and the CachyOS rules. All jobs use the same
source bundle. The APK version contains both release numbers, and package reuse
also checks the signed record of both commits and archive checksums.

To share a source selection between independent local builds, run
`python3 scripts/ananicy_sources.py --output /path/to/ananicy-sources` once and pass
`--ananicy-inputs /path/to/ananicy-sources` to the build, reuse, merge, and clean
rebuild commands. The Actions run retains this bundle as the `ananicy-sources`
artifact. Keep the bundle to rebuild with the same upstream sources later.

Existing desktop installations can opt in with `doas apk add uflinux-ananicy`.
Place local overrides under `/etc/ananicy.d/90-local/` and apply changes with
`doas rc-service ananicy-cpp restart`. First installation enables the service
for the next boot. Use `doas rc-update del ananicy-cpp default` to disable it at
boot.

Ananicy uses eBPF process events when available on x86_64, aarch64 and riscv64.
It falls back to Netlink events and then to a process scan every two seconds.
Rules can use PCRE2, explicit CPU affinity, and latency hints on kernels that
support them. UFLinux controls cgroup placement and OOM behavior.

| Processes | Nice |
| --- | ---: |
| [UFlinux compositor](compositor.md) | -5 |
| Lockscreen | -4 |
| Desktop shell | -3 |
| Desktop apps, Files provider, RDP session, Wolf, and VA-API encoder | -2 |
| Greetd and desktop portals | 0 |
| Bulk file indexing and software catalog refresh | +5 |

Bulk indexing and catalog refresh also use best-effort I/O priority 6. The
Files and RDS packages give the index worker and VA-API encoder distinct
process names so their rules target those workers.

The [compositor](compositor.md), ConnMan and GPU Screen Recorder aports use
Clang 23 with `-O3` and full LTO. On x86_64 and aarch64 every package build
also uses instrumentation PGO and LLVM BOLT. The builder compiles BOLT from
the pinned LLVM source. The aports train locally and run the workloads again
against the finished binaries. The temporary compositor built solely to host
Settings training uses the plain LTO build and stays outside the release.

ConnMan exercises manager, VPN and client operations on a private D-Bus
session. GPU Screen Recorder exercises startup, argument parsing and the CLI
and KMS helpers. The compositor uses software rendering with virtual monitors
and GTK clients. GPU capture and encoding require a separate hardware workload.

The package stage archives the profiles in `clang-aport-profiles.tar.gz`.
Clean rebuilds pass the matching archive with `--clang-aport-profiles`.
For a compositor shard, the archive must contain only the
`uflinux-compositor/` directory. CI compares the unsigned compositor package
against a clean replay on both native architectures.

After every origin succeeds, collect their outputs before running `sign`, `image`
and `verify` as usual:

```sh
python3 scripts/merge-packages.py --arch x86_64 --version 0.1.0
```

Collection rejects missing APKs, stale hashes, mixed source commits, different
build settings and incomplete native reproducibility proofs. It retains a public
key per APK; the signing stage verifies each original signature against that key
before replacing its development signature. Development private keys are not uploaded.
Each native origin must have its clean-rebuild report before collection succeeds.
See [local parallel-build validation](parallel-build-validation.md) for completed
checks and their scope.

## Published package reuse

An origin that has not changed does not need to be compiled again: its already
published APKs are downloaded from the repository and turned into the same kind of
shard that a compile job writes, so `merge-packages.py`, `sign`, `image` and the
publish gate work unchanged.

```sh
python3 scripts/reuse-packages.py --arch x86_64 --version 0.1.0 --list
python3 scripts/reuse-packages.py --arch x86_64 --version 0.1.0 --package uflinux-lockscreen
```

`--list` prints the origins that can be reused and writes nothing; `--package`
fetches one origin into `out/package-shards/ARCH/ORIGIN`. Run it before
`scripts/build.sh --stage packages`, and compile whatever it declines to reuse.
The script needs no root privileges and no chroot, and it uses the same
`APK_REPOSITORY_URL` and `SOURCE_DATE_EPOCH` as the build so that a fetched shard
and a compiled one agree on every shared build setting.

An origin is reusable only when the published release history
(`<repository>/releases.json`) already contains every APK of the origin at the exact
`name-version-rN` the current sources describe. Since the version comes from the tag
or `config/sources.lock.json`, the signal for "this origin changed" is the `pkgrel`
in `aports/ORIGIN/APKBUILD`: bumping it makes the origin ineligible until the new
build is published. The `uflinux-ananicy` version comes from the build's source
bundle. Its APK also carries both selected upstream source identities.

The download is checked before it is kept: the APK must carry the expected origin,
version and architecture, its embedded signature must verify against the published
release key, and its recorded build inputs must match the current lockfile. A
reused shard is marked as such, and `merge-packages.py` then reports it separately
instead of demanding a clean-rebuild proof that was never produced locally.

Every origin is eligible, including the ones that normally hand profiling inputs to
a release: a job that did not compile generates no BOLT, PGO or Clang profile, so a
reused shard retains deterministic empty archives under the names a compiled shard
would use, and the release asset set is unchanged. `uflinux` is listed too, but its
version is the distribution version, so it is reusable only on a release tag that
matches an already published release. If the repository is unreachable,
`releases.json` is missing, or a downloaded APK fails any check, the origin simply
compiles: reuse never turns a network problem into a build failure.

In GitHub Actions each compile job runs the script for its own origin before
compiling, and skips the compiler cache, the musl profiling tools, the compile and
the clean-rebuild steps when the fetch produced a complete shard. Every job still
uploads a shard, so image assembly is unaffected.

The package manifest lists the current APKs for each architecture.
The x86_64 extra is the NVIDIA driver origin (five: meta, libraries, utilities,
firmware and OpenCL), which is published but not on the ISO, so it reaches an
installed system through the Settings app rather than the image.
ConnMan's pinned
upstream source and Alpine compatibility patches are retained with build inputs.

- `packages`: root installs recipe dependencies with `SUDO_APK=apk abuild -F deps`;
  the unprivileged builder runs plain `abuild`, including dependency validation,
  locked Cargo fetch, frozen release build and tests, and development signing.
  Root removes temporary dependencies afterward, including after build failures.
  This avoids target setuid helpers, which cannot elevate under QEMU user
  emulation. Dependency records and input archives are retained.
- `sign`: verifies the incoming development signatures, signs the APKv3 packages with the release key, signs indexes, and verifies the resulting packages.
- `image`: uses Alpine mkimage, a custom profile, an APK cache, and a reproducible
  configuration overlay. Initramfs and the signed modloop use Zstandard level 19;
  SquashFS uses 128 KiB blocks without XZ-specific BCJ filters. An image-only copy
  of Alpine’s `update-kernel` selects these formats and requires kernel Zstandard
  support. The installed upstream helper remains intact. Both image formats and
  the initramfs stream are checked after ISO extraction. Compression settings and
  the helper patch checksum are recorded in the source lock. The apk-tools 3 and
  compression patches are in `patches`; see [compression details](compression.md).
- `verify`: installs the custom packages through apk, tests a headless desktop and toplevel
  controls against the resident desktop shell (quick-settings panels, Start menu and
  wallpaper drawing), checks every shipped executable's architecture and library linkage, and
  exercises the installer safeguards. Firmware boot and disk installation are separate VM jobs.
- `device` (with `--device`): installs the target's package set into a separate
  chroot, configures an installed (non-live) system, regenerates the initramfs
  without a modloop, and writes a raw GPT disk image without loop devices or
  mounts. The assembled disk is re-read and checked for its geometry, identifiers,
  boot files and initramfs compression before it is compressed.

Every boot file a stage produces — the ISO's GRUB menu, the installer's
`grub.cfg`, a device image's `cmdline.txt` or `extlinux.conf` — is written by
`uflinux-boot-menu`, which appends the CPU mitigation token from
`/etc/uflinux/boot.conf`. That file ships with `mitigations=off`, so builds boot
with the speculative-execution workarounds disabled. To ship the kernel's own
choice instead, set `mitigations=auto` in that file; a token written into a
board command line in `config/devices.json` is discarded, because the generator
strips any inherited `mitigations=` before appending its own. The live ISO always
shows the themed GRUB menu for 30 seconds. On an installed system, the file's
`boot_menu` token controls visibility. `menu` shows the theme for five seconds,
and the installer defaults to `hidden` for boots that go straight to the startup
animation. A caller generating for another root can pass `UFLINUX_MITIGATIONS`
and `UFLINUX_BOOT_MENU` to supply the target's policy. See
[Settings](settings.md#cpu-vulnerability-mitigations).

The `uflinux-grub` package builds matching GRUB tools and platform modules
under `/usr/lib/uflinux/grub`. Its menu viewer activates only when the generated
configuration sets `uflinux_page`. The `uflinux-defaults` package builds the
[theme and fonts](bootsplash.md#boot-menu) once for live media, the installer
and GRUB device images. Rebuilding an image picks up the new viewer and
assets. Package upgrades leave existing boot partitions in place.

The chroot exposes proc and selected device nodes, but not host sysfs. It is a
build environment, not a security boundary for hostile source code. GitHub uses
fresh disposable VMs and never supplies release private keys to compilation.

Outputs:

| Directory | Contents |
| --- | --- |
| `out/images/ARCH` | ISO and SHA-256/SHA-512 sidecars |
| `out/devices/ARCH` | Device disk images (`img.zst`) and their SHA-256 sidecars |
| `out/package-shards/ARCH/ORIGIN` | Isolated compile outputs before collection |
| `out/packages/ARCH` | Build-signed APKs and their public key |
| `out/repository/ARCH` | Final signed APKs and `Packages.adb` |
| `out/metadata/ARCH` | Source/build records, hashes, package lists, SPDX inventory |
| `out/checks/ARCH` | Headless desktop logs, screenshot, memory, validation result |
| `out/vm/ARCH/MODE` | Actual ISO/install/reboot console logs and result |
| `out/inputs/ARCH` | Compressed package, source, and Cargo inputs for rebuilding |

Release runs and manual runs with `retain_rebuild_inputs` enabled keep the
`inputs-ARCH` workflow artifacts for seven days. They include build APK caches,
Cargo registry sources and indexes, verified upstream source archives, and
image APK caches. Compiler targets remain in the Actions cache. Parallel jobs
keep each package’s build inputs under `out/inputs/ARCH/ORIGIN`. Restore each
archive into its origin's cache directory. Image APK inputs remain
shared at architecture level. This keeps exact input sets from independent jobs
without overwriting indexes or Cargo metadata. Sequential builds retain the
original four-archive format. To reconstruct an older build, use
its source commit and recorded epoch, unpack the input caches, and resolve the
recorded APK revisions from those saved packages. If mirrors have removed those
revisions, create a local signed repository from the retained APKs and explicitly
use it in the build environment. The default command still resolves current
packages from the stable branch; it is not an automatic offline replay mode.

The SPDX file inventories APKs physically bundled in the ISO, including packages
available for installation but not automatically installed at live boot. It is
not a claim that every cached package is running. Build/verify environment package
lists also contain build or test tools and are labeled by stage.

Publication requires every custom package that is not a `-dbg`, `-doc` or `-dev`
subpackage to appear in that inventory with the same checksum as the published
APK. The exception is the device-only set in `ISO_EXCLUDED_PACKAGES`
(`scripts/builder.py`): those APKs are built, signed and published so that device
disk images can install them from the release repository, but the live system
never pulls them in, so requiring them in the ISO would block every release.
A subpackage split out under a custom suffix gets no automatic dependency on its
main package, so such a recipe has to declare one; otherwise the main package is
published but never installed, and the release is refused.

Original APK license annotations are retained in SPDX `licenseComments`.
`licenseDeclared` and `licenseConcluded` use `NOASSERTION`: Alpine annotations can
contain non-SPDX strings or omit boolean operators, and this inventory does not
guess how to reinterpret them.

The native CI jobs also rebuild each origin with a fresh compiler target directory and compare
the APKv3 identities of all custom packages. Publication
requires that report to match the exact native package set being published.

The build sets `SOURCE_DATE_EPOCH`, UTC, stable paths, normalized tar metadata,
and gzip without timestamps. GitHub uses the source commit time. These controls
help reproducibility; byte-for-byte reproducibility is not claimed until two
clean builds with identical resolved packages have been compared.

The ordinary Rust package builds use `opt-level=s`, eight codegen units, abort-on-panic, and
dynamically linked Alpine libraries. Settings, the installer, first-boot setup and the lock screen enable fat LTO in
their APKBUILDs. Release builds use
Cargo's default Rust debug-info level; Alpine still splits any available debug
symbols into the debug APKs. There is no `target-cpu=native` or host instruction-set tuning.

For pushed release tags on native x86_64 and aarch64, the Settings origin builds
the five trained executables with `opt-level=3`, fat LTO, PGO and BOLT. It trains the
instrumented binaries on private D-Bus and headless UFlinux and uses the same
workloads to check the final executables. To run that package shard locally on
the matching architecture, add `--settings-pgo` to the package-stage command.
The compile artifact includes `settings-pgo-profiles.tar.gz`. The native x86_64
clean rebuild replays that archive with a fresh compiler target directory.

Remote Desktop Services is optimized the same way, but no longer here: the workspace
has its own repository and the apps repository builds it, trained by starting the
broker, logging in through the web gateway and driving the control client, because
that repository already builds the `llvm23-bolt` package this kind of build needs and
this one would otherwise have had to compile BOLT out of the LLVM sources on every
native shard. The images still install `uflinux-rds` by default; the `apps` section of
`config/sources.lock.json`, described above, is what pins the repository that does it.

Settings, the desktop shell and the screencapture tool share `settings/Cargo.lock`. Their UIs link GTK4;
the session service and privileged helper do not. `cargo auditable` records dependency data.
The eight Settings APKs cover the GUI, desktop shell, screencapture tool,
daemon compatibility package, system helper, OpenRC, documentation and debug symbols.

Use `--stage packages --package uflinux-install` to build just the installer.
Its APKBUILD uses the same workspace archive as Settings and first-boot setup.
The installer builds its graphical, terminal and backend binaries with
`opt-level=s` and fat LTO on every architecture, including release builds.
The recipe also packages the Python CLI, icons, desktop entry and both gettext
domains. Run `python3 scripts/update-checksums.py` after changing the CLI or its
catalogs. The builder adds the workspace checksum when staging the recipe.

The Start menu is not a separate crate in the workspace: its sources
live in `settings/start-menu/src` and are compiled into `uflinux-desktop` with `#[path]`
module declarations, so the taskbar, its panels and the Start menu are one process.

After editing Settings source or data, run:

```sh
cargo fmt --manifest-path settings/Cargo.toml --all
python3 scripts/check.py
```

The source bundle is a sorted, uncompressed USTAR archive with normalized headers;
the build calculates its SHA-512 and inserts it into the staged APKBUILD. Run
`python3 scripts/settings-source.py --update` when changing the Settings version.
Build preparation removes only project-crate compiler artifacts to avoid stale
Cargo fingerprints from normalized source timestamps; dependency caches survive.
CI cache keys track upstream inputs, build settings and Cargo locks independently
of the changing project-source hash. Static checks need Python 3.11; compiling
Settings requires Alpine's GTK4/layer-shell, PulseAudio client, polkit-agent,
elogind, Vulkan/EGL and GLib development packages listed in its APKBUILD.

The Power panel uses Alpine's TLP 1.10 series, with the three-profile interface
introduced in 1.9. Power packages are checked for all four architectures. Tests
run the actual BusyBox ACPI parser in a private chroot with synthetic input events;
the installed x86_64 VM verifies real TLP transitions, the desktop's shared power status and
physical-key Do nothing/Shut down behavior. TLP is never executed on the build
host. Live VM tests allocate 4096 MiB. The diskless root unpacks the desktop and
full Papirus icon theme into tmpfs, whose default capacity is 75 % of RAM. This
is separate from the installed reference target; a 2048 MiB live VM exhausted
its root filesystem during boot after the artwork/theme addition. The runner
rejects boot-time APK database errors and logs root byte/inode capacity.
The installed x86_64 test still uses 512 MiB, one display and no swap.
The 512 MiB VM uses an interpreter installed from signed media solely for
measurement; Python is not an installed-desktop dependency.

To preserve an older development ISO, choose a separate `--outdir out-settings`
and fresh `--workdir .state/settings`. Do not reuse results after changing inputs.

OpenRC starts independent services in parallel for both live and installed
systems. `uflinux-defaults` supplies `rc_parallel="YES"` in
`/etc/rc.conf.d/uflinux.conf`; dependencies still determine service ordering.
Edit this file to set `rc_parallel="NO"` when diagnosing boot issues. APK preserves
local edits during upgrades. This setting takes effect on the next boot.

OpenRC supervises ConnMan, iwd, the thin-pool monitor (`uflinux-device`) and
the power-button handler (`uflinux-acpid`). A daemon that exits while its
service is running restarts after three seconds. After five restarts within
60 seconds, another exit leaves the service stopped. Check `/var/log/messages`
for `supervise-daemon` diagnostics, correct the problem and start the service
again with e.g. `doas rc-service connman start`. Use `rc-service` to stop a
service intentionally. The normal boot dependencies and runlevels still apply.

The defaults are in `/etc/rc.conf.d/uflinux-supervision.conf`. Administrators
can override `respawn_delay`, `respawn_max` and `respawn_period` in the
corresponding `/etc/conf.d/` file or set `supervisor="start-stop-daemon"`
to disable supervision for just that service. Reboot after changing supervisors.
The power-button daemon keeps its own PID in `/run/uflinux-acpid.pid`.

`uflinux-defaults` also supplies the system-wide shell prompt in
`/etc/profile.d/30-uflinux-prompt.sh`: a cyan `user@host path ❯` prompt for the
busybox ash that every account logs into. `/etc/profile` sources it for login
shells, and the desktop session exports `ENV` pointing at the same file so a
terminal emulator started from the compositor gets the prompt too. A personal
`~/.profile` or `~/.ashrc` still overrides it.

`uflinux-defaults` also carries the kernel and I/O tuning. OpenRC's `sysctl`
service (enabled at `boot` in every profile) reads
`/etc/sysctl.d/60-uflinux.conf`, which raises the free-page watermarks, sets
`vm.swappiness=130`, keeps the dentry cache, and caps the writeback backlog at fixed byte thresholds
so a flush can't stall a desktop session on a hard drive. It sets `fq_codel` as
the default qdisc, which needs `sch_fq_codel` loaded first; the kernel builds
it as a module, so `/usr/lib/modules-load.d/uflinux-fq-codel.conf` asks the
`modules` service for it. The congestion control is left alone on purpose: the
UFLinux kernel is built with BBRv3 as its default.
`/usr/lib/udev/rules.d/60-uflinux-bfq.rules` selects BFQ with low-latency mode
on physical disks where the scheduler is available and raises read-ahead on
rotating media.

Local sysctl overrides go in a later drop-in in `/etc/sysctl.d` or in
`/etc/sysctl.conf`. TLP applies its active profile's `MAX_LOST_WORK_SECS` to
`vm.dirty_writeback_centisecs` and `vm.dirty_expire_centisecs` after OpenRC's
sysctl service. Configure those timers through TLP. A file of the same name in
`/etc/udev/rules.d` overrides the vendor udev rule.

### UFLinux musl

`aports/musl` contains the APKBUILD and UFLinux-specific sources. The builder
supplies the unchanged Alpine files from the pinned aports archive. The signed
repository publishes the package set with a `99.`
version prefix so APK selects it during normal installs and upgrades. The loader
reports the original musl version. The shared and static libraries use mimalloc
3.7.0 with `MI_SECURE=0` on all four targets. The builder fetches the pinned
mimalloc Git commit in `config/sources.lock.json`, verifies the generated archive's
checksum, and includes it in the offline rebuild inputs. UFLinux package PGO
and BOLT runs are limited to x86_64 and aarch64. The riscv64 and ppc64le builds
retain their normal compiler optimization flags.

The recipe compiles musl with `-O3 -fno-plt` on all four targets. On x86_64 and
aarch64, BellSoft's glibc-string 2.43.1 supplies CPU-dispatched memory and string
routines in both libc libraries. The builder verifies the pinned source archive
and saves it with the package shard's offline build inputs. Because those sources
are arch specific, the recipe appends them and their checksums together in a
conditional block at the end of the file; abuild matches a source with the
checksum at the same position, so both lists must keep the same order. That block
is maintained by hand, since `abuild checksum` rewrites the checksums as one
unconditional block and would break the ppc64le and riscv64 builds.

On an Ubuntu 26.04 build host, install `bolt-22` and `linux-perf` to build
and collect a musl profile on a supported architecture.

```sh
sudo bash scripts/build.sh --arch x86_64 --stage packages --package musl --refresh-musl-bolt-profile
```

Use a native runner for each profiled architecture. The profiling
command needs permission to use Linux perf events. The profile is saved in
`out/package-shards/ARCH/musl/inputs/ARCH/musl-bolt-profiles.tar.gz`. Pass that
archive as `--musl-bolt-profiles PATH` to reproduce the rewrite on an identical
input ELF and BOLT version. To make a profile the default for subsequent
builds, add its archive at `profiles/musl-bolt/ARCH.tar.gz`. When that archive is
absent, the package job records a fresh profile.

When Alpine updates musl, refresh the pinned recipe and patches, update the
upstream fields in `config/sources.lock.json`, and regenerate the BOLT profiles.
Start a new UFLinux package revision whenever the input or profile changes.
The repository rejects changes to a package with an already published version.

To return to Alpine musl, disable the UFLinux repository temporarily and use
`apk add` with explicit Alpine versions for `musl` and every installed musl split
package in one transaction. Remove those version constraints before resuming
normal Alpine updates. Re-enabling the UFLinux repository makes its `99.`
packages eligible again.
