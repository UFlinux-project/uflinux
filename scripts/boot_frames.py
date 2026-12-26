"""Sample actual QEMU scanout before login. Match the moving blue arc, independently of firmware artwork."""
import hashlib
import json
import threading
import time
from contextlib import contextmanager

from vm_control import qmp


def spinner(width, height, data):
    """Recognize the 48px two-step throbber and return its angular position."""
    import math
    for scale in (1, 2):
        x0, y0 = width // 2, round(height * .60)
        radius = 24 * scale
        if radius >= min(x0, y0, height - y0):
            continue
        points = []
        for y in range(-radius, radius):
            offset = ((y0 + y) * width + x0 - radius) * 3
            row = data[offset:offset + 6 * radius]
            for i in range(0, len(row), 3):
                if row[i] < 60 and 70 < row[i+1] < 175 and row[i+2] > 140:
                    points.append((i // 3 - radius, y))
        if not 30 * scale**2 <= len(points) <= 165 * scale**2:
            continue
        ring = [(x, y) for x, y in points if (14*scale)**2 <= x*x+y*y <= (22*scale)**2]
        if len(ring) >= .9 * len(points):
            return round(math.degrees(math.atan2(sum(y for _, y in ring), sum(x for x, _ in ring))))
    return None


def animated(frames):
    previous = None
    for frame in frames:
        angle = frame.get("spinner")
        if angle is None:
            continue
        if previous and (frame["width"], frame["height"]) == previous[:2]:
            diff = (angle - previous[2]) % 360
            if 10 <= diff <= 350:
                return True
        previous = frame["width"], frame["height"], angle
    return False


def describe(frame):
    magic, size, maximum, data = frame.split(b"\n", 3)
    width, height = map(int, size.split())
    if magic != b"P6" or maximum != b"255" or len(data) != width * height * 3:
        raise ValueError("Invalid QEMU scanout")
    # Sample whole RGB triples at a stride relatively prime to common widths.
    pixels = list(zip(data[::291], data[1::291], data[2::291]))
    lit = sum(max(p) >= 16 for p in pixels)
    # The stock theme leaves the left edge black. A sparse bright strip there
    # is characteristic of a getty, services or compositor diagnostics.
    edge = sum(min(rgb) > 140 for pixel, rgb in enumerate(pixels) if pixel * 97 % width < width // 6)
    return dict(width=width, height=height, spinner=spinner(width, height, data), black=not lit,
                lit_percent=round(100 * lit / len(pixels), 2), text_like=edge >= 3 and lit * 8 < len(pixels),
                blue=sum(b > 120 and g > 50 and r < 80 for r, g, b in pixels),
                white=sum(min(p) > 200 for p in pixels))


def transition(frames):
    """Report what was actually sampled. Firmware and pre-splash blanks are separate."""
    start = next((i for i, frame in enumerate(frames) if frame["spinner"] is not None), None)
    if start is None:
        return None
    samples = frames[start:]
    return dict(first_spinner_ms=samples[0]["ms"],
                pre_splash_black_samples=sum(f["black"] for f in frames[:start]),
                black_ms=[f["ms"] for f in samples if f["black"]],
                text_like_ms=[f["ms"] for f in samples if f["text_like"]],
                max_gap_ms=max((b["ms"] - a["ms"] for a, b in zip(samples, samples[1:])), default=0))


@contextmanager
def trace(state, out, name, *, require_animation=False):
    stop = threading.Event()
    start = time.monotonic()
    path = (state / "scanout.ppm").resolve()
    frames = []
    errors = []

    def sample():
        while not stop.is_set():
            if not (state / "qmp.sock").exists():
                stop.wait(0.05)
                continue
            try:
                with qmp(state) as request:
                    saved = set()
                    snapshots = set()
                    while not stop.is_set():
                        before = time.monotonic()
                        request("screendump", {"filename": str(path)})
                        frame = path.read_bytes()
                        item = describe(frame)
                        item["ms"] = round((time.monotonic() - start) * 1000)
                        item["sha256"] = hashlib.sha256(frame).hexdigest()
                        frames.append(item)
                        if item["spinner"] is not None and len(saved) < 2 and item["spinner"] not in saved:
                            (out / (name + ("-second.ppm" if saved else "-candidate.ppm"))).write_bytes(frame)
                            saved.add(item["spinner"])
                        if name == "installed" and saved:
                            for key in ("black", "text_like"):
                                if item[key] and key not in snapshots:
                                    (out / f"{name}-{key}.ppm").write_bytes(frame)
                                    snapshots.add(key)
                        # Include the time spent taking and analysing the dump.
                        interval = .025 if name == "installed" else .1
                        stop.wait(max(0, interval - (time.monotonic() - before)))
            except (OSError, ValueError, RuntimeError) as error:
                if len(errors) < 5:
                    errors.append(str(error))
                stop.wait(0.1)

    thread = threading.Thread(target=sample, daemon=True)
    thread.start()
    try:
        yield
    finally:
        stop.set()
        thread.join()
        path.unlink(missing_ok=True)
        changes = sum((a["width"], a["height"]) != (b["width"], b["height"])
                      for a, b in zip(frames, frames[1:]))
        report = dict(animated=animated(frames), transition=transition(frames), frames=frames, mode_changes=changes, errors=errors)
        (out / (name + "-frames.json")).write_text(json.dumps(report, indent=2) + "\n")
    if require_animation and not report["animated"]:
        raise RuntimeError(f"No moving Plymouth spinner during {name} boot. See {out}/{name}-frames.json")
    if name == "installed" and require_animation:
        handoff = report["transition"]
        if handoff["black_ms"] or handoff["text_like_ms"]:
            raise RuntimeError(f"Possible blank or console after Plymouth. See {out}/{name}-frames.json")
