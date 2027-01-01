"""Installed VM only. Check actual PAM delegation and foreground transitions."""
import os
from pathlib import Path
import pwd
import subprocess
import time
import tempfile

root = Path("/sys/fs/cgroup")
user = pwd.getpwnam("alice")
launcher = "/usr/libexec/uflinux-workload"


def group(pid):
    lines = Path(f"/proc/{pid}/cgroup").read_text().splitlines()
    return root / next(line[4:] for line in lines if line.startswith("0::/"))


def eventually(check):
    for _ in range(150):
        if check():
            return
        time.sleep(0.04)
    raise AssertionError(check.__doc__ or "scheduling transition timed out")


def shell():
    for pid in subprocess.check_output(["pidof", "uflinux-desktop"], text=True).split():
        if b"--daemon" in Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0"):
            return pid
    raise AssertionError("no desktop daemon")


def weight(path):
    return int((path / "cpu.weight").read_text())


pid = shell()
env = dict(item.split("=", 1) for item in Path(f"/proc/{pid}/environ").read_text().split("\0") if "=" in item)
session = group(pid).parent
assert session.name.startswith(f"uflinux-{user.pw_uid}-"), session
assert group(pid) == session / "shell"
assert (session / "compositor/cgroup.procs").read_text().strip()
assert session.stat().st_uid == 0
assert (session / "apps").stat().st_uid == user.pw_uid
assert (session / "apps/cgroup.max.depth").read_text().strip() == "1"
assert (session / "apps/cgroup.max.descendants").read_text().strip() == "256"
assert not Path("/etc/init.d/ananicy-cpp").exists()
assert subprocess.run(["apk", "info", "-e", "uflinux-ananicy"]).returncode != 0
for role, expected in {"base": 100, "compositor": 600, "shell": 400, "lock": 400,
                       "apps": 400, "background": 20, "index": 10, "stream": 300}.items():
    assert weight(session / role) == expected, role
    assert (session / role / "cpu.weight").stat().st_uid == 0


def as_shell():
    (session / "shell/cgroup.procs").write_text("0")
    os.initgroups(user.pw_name, user.pw_gid)
    os.setgid(user.pw_gid)
    os.setuid(user.pw_uid)
    os.chdir(user.pw_dir)


def launch(*args, role="app"):
    return subprocess.Popen([launcher, role, *args], env=env, preexec_fn=as_shell,
                            stdout=subprocess.PIPE, text=True)


def prioritize(enabled):
    subprocess.run(["gdbus", "call", "--session", "--dest", "org.uflinux.Compositor1",
                    "--object-path", "/org/uflinux/Compositor1", "--method",
                    "org.uflinux.Compositor1.Configure", "{'priority': uint32 %d}" % enabled],
                   env=env, preexec_fn=as_shell, check=True)


# Hold the real workers at their input boundaries so short jobs can be
# checked deterministically without starting an index or accessing the net.
with subprocess.Popen(["/usr/libexec/uflinux-searchd", "--index-worker"], env=env,
                      preexec_fn=as_shell, stdin=subprocess.PIPE) as worker:
    try:
        eventually(lambda: group(worker.pid) == session / "index")
    finally:
        worker.terminate()

with tempfile.TemporaryDirectory() as config:
    prefs = Path(config) / "preferences.json"
    os.mkfifo(prefs)
    os.chown(prefs, user.pw_uid, user.pw_gid)
    os.chown(config, user.pw_uid, user.pw_gid)
    for args, role in [(["--login"], "background"), (["--unattended"], "background")]:
        with subprocess.Popen(["/usr/libexec/uflinux-software-refresh", "refresh", "--offline", *args],
                              env=dict(env, UFLINUX_SOFTWARE_CONFIG_DIR=config),
                              preexec_fn=as_shell) as worker:
            try:
                eventually(lambda: group(worker.pid) == session / role)
            finally:
                worker.terminate()

# The shell and its very first child must be grouped before either maps a window.
with launch("sh", "-c", "cat /proc/self/cgroup; cat /proc/$$/cgroup") as early:
    lines = early.communicate(timeout=5)[0].splitlines()
    assert early.returncode == 0 and len(lines) == 2 and lines[0] == lines[1]
    assert lines[0].endswith(f"/{session.name}/apps/app-{early.pid}"), lines

# Files and Store ask the settings helper for the same transient entry.
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory) / "Scheduling.desktop"
    path.write_text("[Desktop Entry]\nType=Application\nName=Probe\nExec=/bin/true %U\n")
    os.chmod(directory, 0o755)
    entry = subprocess.check_output(["/usr/libexec/uflinux-gpu", "entry", path.name, path],
                                    preexec_fn=as_shell, env=env, text=True)
    assert f"Exec={launcher} app /bin/true %U" in entry, entry

# Force a full subtree without creating 256 groups. A fresh launch must
# reclaim empty groups without disrupting an existing application.
apps = session / "apps"
limit = apps / "cgroup.max.descendants"
with launch("sleep", "20") as sleeper:
    try:
        eventually(lambda: group(sleeper.pid).parent == apps)
        original = group(sleeper.pid)
        limit.write_text(str(len(list(apps.glob("app-*")))))
        with launch("cat", "/proc/self/cgroup") as proc:
            membership = proc.communicate(timeout=6)[0]
            assert membership.strip().endswith(f"/apps/app-{proc.pid}")
        assert group(sleeper.pid) == original
    finally:
        limit.write_text("256")
        sleeper.terminate()

# GTK is part of every installed image. Avoid a dependency on a particular
# terminal or a D-Bus singleton that might forward the second launch.
fixture = """
import ctypes as c
gtk = c.CDLL("libgtk-4.so.1")
gtk.gtk_init()
gtk.gtk_window_new.restype = c.c_void_p
window = c.c_void_p(gtk.gtk_window_new())
gtk.gtk_window_set_default_size(window, 280, 160)
gtk.gtk_window_present(window)
while True:
    gtk.g_main_context_iteration(None, 1)
"""
windows = []
try:
    for n in range(2):
        # Simulate both a direct Exec and a process activated by the neutral
        # session bus. The latter must be grouped on first Wayland focus.
        app = launch("python3", "-c", fixture, role="base" if n else "app")
        windows.append(app)
        current = session / "apps" / f"app-{app.pid}"
        eventually(lambda: current.is_dir() and weight(current) == 400)
        assert group(app.pid) == current
        if n:
            assert weight(previous) == 100
        previous = current
    prioritize(False)
    eventually(lambda: weight(current) == 100)
    prioritize(True)
    eventually(lambda: weight(current) == 400)
    app.terminate()
    app.wait(timeout=5)
    eventually(lambda: weight(current) == 100)
finally:
    for app in windows:
        app.terminate()
        app.wait(timeout=5)
