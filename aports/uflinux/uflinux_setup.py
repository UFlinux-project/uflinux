"""Shared account preferences, software catalogs and package progress for UFLinux."""
import gettext
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


def message_codes(args):
    variables = ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG")
    if args in (["--apply-mounted"], ["--apply-setup"]):
        variables = ("UFLINUX_INSTALL_LANGUAGES", *variables)
    preferred = next((os.environ[key] for key in variables if os.environ.get(key)), "")
    codes = []
    for locale in preferred.split(":"):
        # Match the session's Language::catalog_codes, including script variants.
        match = re.fullmatch(r"([a-zA-Z]+)(?:_([a-zA-Z0-9]+))?(?:\.[a-zA-Z0-9-]+)?(?:@([a-zA-Z]+))?", locale)
        if not match:
            continue
        language, territory, variant = match.groups()
        if language in {"C", "POSIX"}:
            break
        base = language.lower()
        code = f"{base}_{territory.upper()}" if territory else base
        if variant:
            codes.append(f"{base}@{variant.lower()}")
            if (base, variant.lower()) in {("ca", "valencia"), ("sr", "ije")}:
                codes.append(base)
        else:
            codes.append(code)
            if code == "zh_HK":
                codes.append("zh_TW")
            elif code not in {"az_IR", "zh_CN", "zh_TW"}:
                codes.append(base)
    return list(dict.fromkeys(codes))


def message_catalog(args, domain="uflinux-install"):
    catalog = gettext.NullTranslations()
    for code in message_codes(args):
        path = Path("/usr/share/locale") / code / "LC_MESSAGES" / f"{domain}.mo"
        try:
            with path.open("rb") as stream:
                catalog.add_fallback(gettext.GNUTranslations(stream))
        except FileNotFoundError:
            continue
    return catalog


class InstallError(RuntimeError):
    def __init__(self, message, **values):
        self.message = message
        self.values = values
        super().__init__(message.format(**values) if values else message)

    def localized(self, tr):
        message = tr(self.message)
        return message.format(**self.values) if self.values else message


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def output(*args, **kwargs):
    return run(*args, stdout=subprocess.PIPE, **kwargs).stdout.strip()


# A line of `sh -x` output: the shell marks every command it runs with pluses and
# continues a command spanning several lines with indentation.
TRACE_LINE = re.compile(r"^\+{1,2}[ \t]|^\s")


def write(root, name, value, mode=0o644):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value)
    path.chmod(mode)


SUITES = {
    "photography-design": ("photocraft", "lightcraft", "vectorcraft"),
    "layout-publishing": ("designcraft", "figcraft", "pdfcraft"),
    "video-animation-audio": ("filmcraft", "anicraft", "effectcraft", "soundcraft", "loopcraft"),
    "3d-cad-fabrication": ("cadcraft", "solidcraft", "stencilcraft", "texturecraft", "materialcraft"),
    "office-productivity": ("wordcraft", "gridcraft", "deckcraft", "notecraft"),
    "email-client": ("hylki>=2.3.2-r1",),
    "development": ("gnome-builder", "git", "build-base"),
    "htpc": ("kodi-wayland",),
    "compatibility": ("uflinux-bridge",),
    "gaming": ("com.valvesoftware.Steam", "com.discordapp.Discord"),
    "virtualization": ("virt-manager", "virt-install", "libvirt-qemu", "libvirt-daemon-openrc",
                       "qemu-img", "qemu-ui-spice-core", "qemu-chardev-spice", "qemu-audio-spice",
                       "qemu-hw-display-virtio-gpu-pci"),
}
SUITE_EXTRAS = {
    "video-animation-audio": ("obs-studio",),
    "3d-cad-fabrication": ("blender",),
}
EMULATORS = {
    "x86_64": ("qemu-system-x86_64", "qemu-hw-display-virtio-vga", "qemu-hw-display-qxl", "ovmf", "seabios"),
    "aarch64": ("qemu-system-aarch64", "edk2"),
    "ppc64le": ("qemu-system-ppc64", "qemu-ppc-firmware"),
    "riscv64": ("qemu-system-riscv64", "opensbi", "edk2"),
}
RELEASE_REPOS = Path("/usr/share/uflinux/repositories")


def suite_packages(suite, arch):
    if suite not in SUITES or (suite == "gaming" and arch != "x86_64"):
        raise InstallError("Unsupported software suite")
    packages = SUITES[suite]
    if suite == "virtualization":
        return packages + EMULATORS[arch]
    if arch in ("x86_64", "aarch64", "ppc64le"):
        return packages + SUITE_EXTRAS.get(suite, ())
    return packages


def supported_nvidia(arch, pci=Path("/sys/bus/pci/devices"),
                     denylist=Path("/usr/share/uflinux/nvidia-noopen-pciids.txt")):
    if arch != "x86_64":
        return False
    try:
        blocked = {int(s, 16) for line in denylist.read_text().splitlines()
                   if re.fullmatch("[0-9a-fA-F]{4}", s := line.split("#")[0].strip())}
        cards = [int((p / "device").read_text(), 16) for p in pci.iterdir()
                 if (p / "vendor").read_text().strip() == "0x10de"
                 and int((p / "class").read_text(), 16) >> 16 == 3]
        return bool(blocked and cards) and all(0x1e00 <= device < 0xffff and device not in blocked for device in cards)
    except (OSError, ValueError):
        return False


def connected(arch):
    # ConnMan has OnlineCheckMode=none. Bound DNS as well as TLS latency.
    import http.client
    import signal
    import urllib.request
    def timeout(*_):
        raise TimeoutError
    previous = signal.signal(signal.SIGALRM, timeout)
    signal.alarm(5)
    try:
        main = next(url for url in RELEASE_REPOS.read_text().splitlines()
                    if url.startswith("https://") and url.endswith("/main"))
        with urllib.request.urlopen(f"{main}/{arch}/APKINDEX.tar.gz", timeout=4) as response:
            return response.read(2) == b"\x1f\x8b"
    except (OSError, StopIteration, ValueError, http.client.HTTPException):
        return False
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)


def suite_sizes(arch):
    # Only use a temporary index cache. No root privileges or package downloads.
    result = {}
    installed = {line[2:] for line in Path("/lib/apk/db/installed").read_text().splitlines()
                 if line.startswith("P:")}
    with tempfile.TemporaryDirectory() as cache:
        for suite in SUITES:
            if suite == "gaming":
                continue  # The wizard shows a download estimate without assuming an installed size.
            try:
                data = subprocess.run(["apk", "--cache-dir", cache, "--repositories-file", str(RELEASE_REPOS),
                                       "--timeout", "4", "query", "--recursive", "--format", "json",
                                       "--fields", "name,file-size,installed-size", *suite_packages(suite, arch)],
                                      capture_output=True, check=True, timeout=12)
                extra = [p for p in json.loads(data.stdout) if p["name"] not in installed]
                result[suite] = [sum(p.get(key, 0) for p in extra) for key in ("file-size", "installed-size")]
            except subprocess.TimeoutExpired:
                break
            except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
                continue
    return result


class Progress:
    def __init__(self, plan, backend, tr=str):
        self.tr = tr
        self.backend = backend
        self.weights = [5, 45, 15 if plan["nvidia"] else 0, 20 if plan["suites"] else 0, 10, 5]
        self.labels = [tr("Preparing storage"), tr("Installing base system"), tr("Installing NVIDIA drivers"),
                       tr("Installing software suites"), tr("Configuring the system"), tr("Finishing installation")]
        self.percent = 0
        self.last = 0
        self.stage = -1
        self.skipped = []

    def send(self, kind, message, **data):
        print("UFLINUX-EVENT " + json.dumps(dict(event=kind, message=message, **data)), flush=True)

    def report(self, stage, fraction=0, operation="", completed=0, total=0):
        now = time.monotonic()
        if self.stage == stage and now - self.last < .2 and fraction != 1:
            return
        self.stage, self.last = stage, now
        work = sum(self.weights[:stage]) + self.weights[stage] * min(1, fraction)
        self.percent = max(self.percent, min(99 if self.backend else 100, int(100 * work / sum(self.weights))))
        if self.backend:
            self.send("progress", "", progress=dict(stage=stage, percent=self.percent, operation=operation,
                                                    completed=completed, total=total))
        elif sys.stderr.isatty():
            fill = self.percent // 5
            print(f"\r\033[K[{'#' * fill}{'-' * (20-fill)}] {self.percent:3}% {self.labels[stage]} {operation}",
                  end="\n" if self.percent == 100 else "", file=sys.stderr, flush=True)

    def retry(self, name):
        if self.backend:
            self.send("retry", name)
            return sys.stdin.readline().strip() == "retry"
        tr = self.tr
        print(tr("Could not install optional software"), name, file=sys.stderr)
        return sys.stdin.isatty() and input(tr("Retry? [y/N] ")).lower() == "y"


def command_lines(stream):
    # setup-disk runs apk --quiet --progress. apk saves and restores the
    # cursor for each repaint without ever writing a newline. Flatpak uses CR.
    pending = b""
    for chunk in iter(lambda: stream.read1(8192), b""):
        parts = re.split(rb"\r|\n|\x1b8\x1b\[0K", pending + chunk)
        pending = parts.pop()
        for part in parts:
            if part:
                yield part.decode(errors="replace")
        if len(pending) > 65536:
            yield pending.decode(errors="replace")
            pending = b""
    if pending:
        yield pending.decode(errors="replace")


def stream_command(command, report, trace=None, env=None):
    """Stream bounded apk/Flatpak output, keeping shell traces out of the UI."""
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          stdin=subprocess.DEVNULL, env=env) as process:
        for line in command_lines(process.stdout):
            if trace:
                trace.write(line + "\n")
            if "\x1b7" in line:
                line, repaint = line.split("\x1b7", 1)
                if percent := re.match(r"\s*(\d{1,3})%", repaint):
                    report(min(int(percent[1]), 99) / 100, "", 0, 0)
            if not line or (trace and TRACE_LINE.match(line)):
                continue
            counter = re.search(r"\(\s*(\d+)/(\d+)\)\s+\S+\s+(\S+)", line)
            if counter:
                current, total = map(int, counter.groups()[:2])
                if 0 < current <= total:
                    report((current - 1) / total, counter[3], current, total)
            elif not trace and (percent := re.search(r"(\d{1,3})%", line)):
                report(min(int(percent[1]), 99) / 100, "", 0, 0)
            if not sys.stderr.isatty() or not counter:
                # The backend merges stderr and stdout. Only Progress can send events.
                if line.startswith("UFLINUX-EVENT "):
                    line = " " + line
                print(line.rstrip(), file=sys.stderr, flush=True)
        if process.wait():
            raise subprocess.CalledProcessError(process.returncode, command)


def write_localization(target, request):
    """Persist the locale, input and time zone validated by the Rust backend."""
    write(target, "etc/uflinux-locale", request["locale"] + "\n")
    write(target, "etc/uflinux-region", request["region"] + "\n")
    write(target, "etc/uflinux-keyboard", "XKB_DEFAULT_LAYOUT=" + request["keyboard"] +
          "\nXKB_DEFAULT_VARIANT=" + request["keyboard_variant"] + "\n")
    write(target, "etc/timezone", request["timezone"] + "\n")
    localtime = target / "etc/localtime"
    localtime.unlink(missing_ok=True)
    localtime.symlink_to("/usr/share/zoneinfo/" + request["timezone"])


def suite_command(name, arch):
    packages = suite_packages(name, arch)
    if name == "gaming":
        return ["flatpak", "install", "--system", "--noninteractive", "-y", "flathub", *packages]
    return ["apk", "--timeout", "25", "--progress", "--cache-predownload", "add", *packages]


def seed_ai(root, request):
    """Import under the owner's uid. Only encrypted setup data crosses the installer boundary."""
    setup = request.get("ai")
    if not setup or setup["config"] == {"enabled": False, "profile": None}:
        return
    account = request["account"]
    user = account["user"]
    profile = setup["config"].get("profile") or {}
    prefix = [] if root == Path("/") else ["chroot", str(root)]
    if "Local" in (profile.get("provider"), profile.get("embedding_provider")):
        run(*prefix, "apk", "add", "uflinux-ai-local")
    # Keep secrets out of argv, environment, logs and the installation journal.
    # su sets the owner's primary and supplementary groups, including render.
    command = """umask 077
    XDG_RUNTIME_DIR=$(mktemp -d) || exit 1
    export XDG_RUNTIME_DIR
    trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT
    unset DBUS_SESSION_BUS_ADDRESS GNOME_KEYRING_CONTROL
    dbus-run-session -- /usr/libexec/uflinux-ai-service --import
    """
    run(*prefix, "su", "-s", "/bin/sh", user, "-c", command,
        input=json.dumps({"password": account["password"], "setup": setup}),
        env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/home/" + user},
        stdout=subprocess.DEVNULL)


def seed_appearance(root, request):
    """Pass only the validated non-secret choices to the new user's first login."""
    choice = request.get("personalization")
    if choice is None:
        return
    user = request["account"]["user"]
    home = root / "home" / user
    with tempfile.NamedTemporaryFile(mode="w", dir=home, delete=False) as stream:
        json.dump(choice, stream)
        owner = home.stat()
        os.fchown(stream.fileno(), owner.st_uid, owner.st_gid)
    os.replace(stream.name, home / ".uflinux-appearance")
