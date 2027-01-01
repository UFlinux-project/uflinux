#!/bin/sh
set -eu
target=$1
test "$(rustc -vV | sed -n 's/^host: //p')" = "$target"
test -z "${CARGO_ENCODED_RUSTFLAGS:-}"
base=${CARGO_TARGET_DIR:?}
work=$base/settings-pgo
profiles=$base/settings-training
replay=${UFLINUX_SETTINGS_PGO_REPLAY:-0}
# A previous interrupted training run may have left instrumented objects.
rm -rf "$work"
mkdir -p "$work/wrapper"
export UFLINUX_SETTINGS_CARGO
UFLINUX_SETTINGS_CARGO=$(command -v cargo)
cat > "$work/wrapper/cargo" <<'WRAPPER'
#!/bin/sh
if [ "${1:-}" = build ]; then
    exec "$UFLINUX_SETTINGS_CARGO" auditable "$@"
fi
exec "$UFLINUX_SETTINGS_CARGO" "$@"
WRAPPER
chmod +x "$work/wrapper/cargo"
# Alpine's linker puts the Cortex-A53 erratum 843419 workaround veneers into the
# aarch64 binaries it links, and BOLT refuses to rewrite one until it is told to drop
# them: "binary contains Cortex-A53 erratum 843419 workaround veneers; pass
# --drop-cortex-a53-843419-veneers only if the BOLTed binary will not run on the
# affected cores". Those cores are Cortex-A53 r0p0 through r0p4, and the erratum is
# about code that changes what lives at an address after it has been fetched, which is
# not what a rewritten binary does to itself; BOLT rewrites every branch anyway. Which
# binaries get veneers is a question about link layout, so the wrapper covers every
# aarch64 build rather than only the one that failed first. The real path is resolved
# before the wrapper directory goes on PATH and written into the wrapper itself, so the
# wrapper cannot recurse.
# Keep the order of BOLT's function passes independent of thread scheduling.
bolt=$(command -v llvm-bolt)
case "$target" in
    aarch64-*) layout=--drop-cortex-a53-843419-veneers ;;
    *) layout= ;;
esac
cat > "$work/wrapper/llvm-bolt" <<BOLTWRAPPER
#!/bin/sh
exec "$bolt" --no-threads $layout "\$@"
BOLTWRAPPER
chmod +x "$work/wrapper/llvm-bolt"
PATH="$work/wrapper:$PATH"
export PATH CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_STRIP=none
RUSTFLAGS="${RUSTFLAGS:-} -Clink-arg=-Wl,-z,nopack-relative-relocs -Csymbol-mangling-version=v0"
case "$target" in
    aarch64-*-linux-musl*) RUSTFLAGS="$RUSTFLAGS -Clink-arg=-Wl,-fini,0" ;;
esac
export RUSTFLAGS
binaries="uflinux-settings uflinux-desktop uflinux-screencapture uflinux-settingsctl uflinux-settings-system"
release=$work/$target/release
# Each workload gets a private temp directory, session bus and headless
# compositor, so several of them can train at once. PGO only runs on the native
# x86_64 and aarch64 shards, where the runners have cores to spare.
jobs=${UFLINUX_PGO_JOBS:-3}
case "$jobs" in
    ''|*[!0-9]*) jobs=3 ;;
esac
test "$jobs" -ge 1 || jobs=3
cc -shared -fPIC -o "$work/system-training.so" scripts/system-training.c
train() {
    echo "Running Settings workload: $1$2"
    timeout --kill-after=10s 150s dbus-run-session -- \
        sh scripts/pgo-train.sh "$1" "$release" "$2" "$work/system-training.so"
}
train_pgo() {
    LLVM_PROFILE_FILE="$work/pgo-profiles/$1-%m-%p.profraw" train "$1" ''
}
train_bolt() {
    train "$1" -bolt-instrumented
}
train_final() {
    train "$1" -bolt-optimized
    readelf -SW "$release/$1-bolt-optimized" | grep -q '\.dep-v0'
}
# The chroot shell is BusyBox ash, which has no `wait -n`, so the workloads run
# in batches of at most $jobs and every batch is reaped before the next starts.
collect() {
    status=0
    for pid in "$@"; do
        wait "$pid" || status=1
    done
    if [ "$status" -ne 0 ]; then
        echo "Settings training workloads failed" >&2
        exit 1
    fi
}
dispatch() {
    worker=$1
    shift
    running=0
    pids=
    for name in "$@"; do
        "$worker" "$name" &
        pids="$pids $!"
        running=$((running + 1))
        if [ "$running" -ge "$jobs" ]; then
            # shellcheck disable=SC2086
            collect $pids
            pids=
            running=0
        fi
    done
    # shellcheck disable=SC2086
    collect $pids
}
has_profile() {
    if ! find "$1" -name "$2" -type f -size +0c | grep -q .; then
        echo "Missing profile $2 in $1" >&2
        exit 1
    fi
}
set -- --frozen --target "$target" --target-dir "$work" \
    -p uflinux-settings -p uflinux-desktop -p uflinux-screencapture \
    -p uflinux-settings-daemon -p uflinux-settings-system
# Only instrument binaries exercised by the training workload. The Bluetooth
# helper has no connected device in the build environment.
for name in $binaries; do
    set -- "$@" --bin "$name"
done
cargo pgo info
if [ "$replay" = 1 ]; then
    cp -R "$profiles/pgo-profiles" "$profiles/bolt-profiles" "$work/"
else
    cargo pgo build -- "$@"
    mkdir -p "$work/pgo-profiles"
    # shellcheck disable=SC2086
    dispatch train_pgo $binaries
    for name in $binaries; do
        has_profile "$work/pgo-profiles" "$name-*.profraw"
    done
    cargo pgo bolt build --with-pgo -- "$@"
    # shellcheck disable=SC2086
    dispatch train_bolt $binaries
fi
for name in $binaries; do
    has_profile "$work/pgo-profiles" "$name-*.profraw"
    has_profile "$work/bolt-profiles/$name" '*.fdata'
done
if [ "$replay" = 0 ]; then
    cp -R "$work/pgo-profiles" "$work/bolt-profiles" "$profiles/"
    # cargo-pgo uses the same Rust flags for BOLT training and optimization.
    # Start the final link from the same empty Cargo target as profile replay.
    rm -rf "$release" "$work/release"
fi
cargo pgo bolt optimize --with-pgo -- "$@"
# shellcheck disable=SC2086
dispatch train_final $binaries
mkdir -p "$base/release"
for name in $binaries; do
    install -m755 "$release/$name-bolt-optimized" "$base/release/$name"
done
cargo auditable build --release --frozen -p uflinux-supervisor --bin uflinux-supervisor --target "$target" --target-dir "$work/headless"
install -m755 "$work/headless/$target/release/uflinux-supervisor" "$base/release/uflinux-supervisor"
cargo auditable build --release --frozen --bin devices --bin uflinux-gpu --bin uflinux-settingsd -p uflinux-settings-daemon --target "$target" --target-dir "$work/headless"
install -m755 "$work/headless/$target/release/uflinux-settingsd" "$base/release/uflinux-settingsd"
cargo auditable build --release --frozen -p uflinux-haptics --target "$target" --target-dir "$work/headless"
install -m755 "$work/headless/$target/release/uflinux-haptics" "$base/release/uflinux-haptics"
install -m755 "$work/headless/$target/release/devices" "$base/release/devices"
install -m755 "$work/headless/$target/release/uflinux-gpu" "$base/release/uflinux-gpu"
rm -rf "$work"
