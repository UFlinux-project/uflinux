"""Guest console expectations and bounded QEMU control connections."""
import codecs
import contextlib
import json
import re
import socket
import time

# The resident desktop provides org.uflinux.Settings1. The old daemon APK
# exists for upgrades and is deliberately absent from fresh installations.
DESKTOP_PACKAGES = (
    "uflinux-desktop-base", "uflinux-desktop", "uflinux-compositor", "uflinux-settings", "uflinux-settings-system",
    "connman", "iwd", "busybox-openrc", "uflinux-lockscreen",
)

# Match the shipped "$ " and "# " prompt suffixes and the arrow suffix used
# by older UFLinux images.
SHELL_PROMPT = r"(?:[$#]|\u276f) "

# doas writes "doas (user@host) password: " in lower case, while the installer
# and getty ask with a capital. Matching either keeps one expectation for every
# prompt the boot tests answer.
PASSWORD_PROMPT = r"[Pp]assword:"
# doas re-prompts once its ticket expires, which it does while the installed
# test runs for tens of minutes. The prompt names the account, so it cannot be
# confused with the command line echoed back by the shell.
DOAS_PROMPT = r"doas \([^)]*\) password: "


class ConsoleScreen:
    """What the audience of a text-mode program sees, rebuilt from its bytes.

    A terminal interface repaints only the cells that changed, so the bytes it
    writes never carry a whole screen: the words of a repaint arrive in pieces,
    and a word left over from the previous screen can be matched by accident.
    The cell grid here follows the stream the way a terminal does, so a test can
    ask what the screen shows instead of what the wire happened to hold."""

    def __init__(self, rows=24, cols=80):
        self.rows, self.cols = rows, cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.row = self.column = 0
        self.pending = bytearray()
        self.sequence = bytearray()
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")

    def feed(self, data):
        """Consume console bytes; a logged pexpect stream hands them over as text."""
        if isinstance(data, str):
            data = data.encode("utf-8", "replace")
        for byte in data:
            if self.sequence:
                self.sequence.append(byte)
                if self._sequence_is_final():
                    self._perform(bytes(self.sequence))
                    self.sequence.clear()
            elif byte == 0x1b:
                self._place()
                self.sequence.append(byte)
            elif byte < 0x20 or byte == 0x7f:
                self._place()
                if byte == 13:
                    self.column = 0
                elif byte == 10:
                    self._newline()
                elif byte == 8:
                    self.column = max(0, self.column - 1)
                elif byte == 9:
                    self.column = min(self.cols - 1, (self.column // 8 + 1) * 8)
            else:
                self.pending.append(byte)
        self._place()

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.grid)

    def shows(self, *needles):
        """Whether the screen holds every word asked for, however the program
        spread a word over separately styled runs."""
        screen = re.sub(r"[^\S\n]+", " ", self.text())
        return all(re.sub(r"\s+", " ", needle).strip() in screen for needle in needles)

    def _place(self):
        if not self.pending:
            return
        for character in self.decoder.decode(bytes(self.pending), False):
            self._put(character)
        self.pending.clear()

    def _put(self, character):
        if self.column >= self.cols:
            self.column = 0
            self._newline()
        self.grid[self.row][self.column] = character
        self.column += 1

    def _newline(self):
        self.row += 1
        if self.row >= self.rows:
            self.grid.pop(0)
            self.grid.append([" "] * self.cols)
            self.row = self.rows - 1

    def _clear(self):
        for row in self.grid:
            row[:] = [" "] * self.cols
        self.row = self.column = 0

    def _sequence_is_final(self):
        sequence = bytes(self.sequence)
        if len(sequence) == 1:
            return False
        introducer = sequence[1:2]
        if introducer == b"[":
            return len(sequence) > 2 and 0x40 <= sequence[-1] <= 0x7e
        if introducer in (b"(", b")", b"*", b"#", b"%"):
            return len(sequence) == 3
        if introducer in (b"]", b"P", b"X"):
            # Operating system commands end in a bell or a second escape, and a
            # terminal that never sees either must not stop drawing forever.
            return sequence.endswith(b"\a") or sequence.endswith(b"\x1b\\") or len(sequence) > 1024
        return len(sequence) == 2

    def _perform(self, sequence):
        if sequence[:2] != b"\x1b[":
            return
        command = chr(sequence[-1])
        values = [int(part) for part in re.findall(rb"\d+", sequence[2:-1])]

        def argument(index, default):
            return values[index] if len(values) > index else default

        if sequence.startswith(b"\x1b[?") and command in "hl":
            # A program's own screen starts blank, which is what its audience sees.
            if any(value in (47, 1047, 1049) for value in values):
                self._clear()
        elif command in "Hf":
            self.row = min(self.rows - 1, max(0, argument(0, 1) - 1))
            self.column = min(self.cols - 1, max(0, argument(1, 1) - 1))
        elif command == "A":
            self.row = max(0, self.row - argument(0, 1))
        elif command == "B":
            self.row = min(self.rows - 1, self.row + argument(0, 1))
        elif command == "C":
            self.column = min(self.cols - 1, self.column + argument(0, 1))
        elif command == "D":
            self.column = max(0, self.column - argument(0, 1))
        elif command == "d":
            self.row = min(self.rows - 1, max(0, argument(0, 1) - 1))
        elif command == "G":
            self.column = min(self.cols - 1, max(0, argument(0, 1) - 1))
        elif command == "J":
            mode = argument(0, 0)
            if mode in (2, 3):
                self._clear()
                return
            for row in range(self.row, self.rows) if mode == 0 else range(0, self.row + 1):
                first, last = 0, self.cols
                if row == self.row:
                    first, last = (0, self.column + 1) if mode == 1 else (self.column, self.cols)
                for column in range(first, last):
                    self.grid[row][column] = " "
        elif command == "K":
            mode = argument(0, 0)
            columns = (range(0, self.cols) if mode == 2 else
                       range(0, self.column + 1) if mode == 1 else
                       range(self.column, self.cols))
            for column in columns:
                self.grid[self.row][column] = " "
        elif command in "LM":
            for _ in range(argument(0, 1)):
                if command == "L":
                    self.grid.insert(self.row, [" "] * self.cols)
                    self.grid.pop()
                else:
                    self.grid.pop(self.row)
                    self.grid.append([" "] * self.cols)
        elif command in "ST":
            for _ in range(argument(0, 1)):
                if command == "S":
                    self.grid.pop(0)
                    self.grid.append([" "] * self.cols)
                else:
                    self.grid.pop()
                    self.grid.insert(0, [" "] * self.cols)




# An installed system ships alpine-base, not util-linux, so a guest command that
# runs after the install cannot reach for findmnt. The mount table is always
# readable, and the shell here is the plain one from alpine-base.
def root_filesystem(fstype):
    """Return a guest shell probe for the filesystem mounted at /."""
    return (f"awk '$2 == \"/\" && $3 == \"{fstype}\" "
            "{ok=1} END {exit !ok}' /proc/mounts")


def press_key(request, key):
    """Release each key explicitly, including repeated password characters."""
    for down in (True, False):
        request("input-send-event", {"events": [{"type": "key", "data": {
            "down": down, "key": {"type": "qcode", "data": key}}}]})
        time.sleep(0.05)


def live_choices(frame):
    """Find the paired Try and Install cards, ignoring the blue sidebar row."""
    magic, dimensions, maximum, pixels = frame.split(b"\n", 3)
    width, height = map(int, dimensions.split())
    if magic != b"P6" or maximum != b"255" or len(pixels) != width * height * 3:
        raise RuntimeError("Unexpected installer screenshot format")
    # The sidebar occupies the left side. Count the blue fill on the right,
    # leaving room for the card icon and label in the middle.
    rows = []
    for y in range(height // 4, height * 9 // 10, 3):
        xs = []
        for x in range(width // 2, width, 3):
            offset = (y * width + x) * 3
            r, g, b = pixels[offset:offset + 3]
            if r < 110 and g > 80 and b > 150 and b > g + 30:
                xs.append(x)
        if len(xs) >= 48:
            rows.append((y, xs[0], xs[-1]))
    if len(rows) < 20:
        return None
    y = rows[len(rows) // 2][0]
    left = min(row[1] for row in rows)
    right = max(row[2] for row in rows)
    return ((left - (right - left) // 2, y, width, height),
            ((left + right) // 2, y, width, height))


def masked_length(frame, dialog, entry):
    """Count separate password bullets inside the GTK entry, ignoring the caret."""
    _, dimensions, _, pixels = frame.split(b"\n", 3)
    width, height = map(int, dimensions.split())
    y = entry[1]
    left = dialog["x"] + 30
    right = dialog["x"] + dialog["width"] - 30
    if not (0 <= left < right <= width and 10 <= y < height - 10):
        raise ValueError("Password field is outside the display")
    # Sample the unused right end for the field background, in either theme.
    def intensity(x, row):
        i = 3 * (row * width + x)
        return sum(pixels[i:i+3]) // 3
    background = intensity(right - 5, y)
    count = run = 0
    for x in range(left, right):
        ink = sum(abs(intensity(x, row) - background) > 85 for row in range(y-9, y+10))
        if 2 <= ink <= 13:
            run += 1
        else:
            count += run >= 3
            run = 0
    return count


def auth_controls(frame, dialog):
    """Find the painted GTK suggested action inside the focused dialog."""
    magic, dimensions, maximum, pixels = frame.split(b"\n", 3)
    width, height = map(int, dimensions.split())
    if magic != b"P6" or maximum != b"255" or len(pixels) != width * height * 3:
        raise RuntimeError("Unexpected authorization screenshot format")
    overlay = dialog.get("overlay")
    if overlay:
        # auth.rs centers a 380px GTK layer with a left-aligned action row.
        left, top = width // 2 - 190, height // 2
        right, bottom = left + 380, top + 160
    else:
        left, top = dialog["x"], dialog["y"]
        right, bottom = left + dialog["width"], top + dialog["height"]
    # Restrict detection to the bottom button row. Ignore thin focus outlines.
    rows = []
    for y in range(max(top if overlay else bottom - 67, top, 0), min(bottom - 12, height)):
        xs = []
        for x in range(max(left + 90, 0), min(right - 18, width)):
            i = (y * width + x) * 3
            r, g, b = pixels[i:i + 3]
            if b > 130 and b > r + 45 and b > g + 20:
                xs.append(x)
        if len(xs) >= 45:
            rows.append((y, xs[len(xs) // 2]))
    if len(rows) < 14:
        return None
    y = rows[len(rows) // 2][0]
    x = sorted(row[1] for row in rows)[len(rows) // 2]
    if overlay:
        if not (20 <= len(rows) <= 52 and rows[-1][0] - rows[0][0] < 55
                and left + 110 <= x <= left + 240):
            return None
        dialog.update(x=left, width=380)
    # The entry sits one control height and an 8px gap above the buttons.
    return (x, y - len(rows) - 8, width, height), (x, y, width, height)


def greeter_button(frame):
    """Locate the blue Sign in or Unlock control in a QEMU PPM frame."""
    magic, dimensions, maximum, pixels = frame.split(b"\n", 3)
    width, height = map(int, dimensions.split())
    if magic != b"P6" or maximum != b"255" or len(pixels) != width * height * 3:
        raise RuntimeError("Unexpected greeter screenshot format")
    coordinates = [(i % width, i // width) for i, (r, g, b) in enumerate(zip(pixels[::3], pixels[1::3], pixels[2::3]))
                   if r < 110 and g > 80 and b > 150 and b > g + 30]
    # The password entry also has a blue focus outline. Its pixels must not
    # pull the detected button upward when waiting for the password prompt.
    if len(coordinates) <= 1000:
        return None
    middle = len(coordinates) // 2
    x = sorted(point[0] for point in coordinates)[middle]
    return x, coordinates[middle][1], width, height


@contextlib.contextmanager
def qmp(state):
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(10)
        connection.connect(str(state / "qmp.sock"))
        stream = connection.makefile("rwb", buffering=0)
        def request(execute, arguments=None):
            stream.write((json.dumps({"execute": execute, "arguments": arguments or {}}) + "\n").encode())
            while True:
                reply = json.loads(stream.readline())
                if "error" in reply:
                    raise RuntimeError("QMP failed: " + str(reply["error"]))
                if "return" in reply:
                    return reply["return"]
        try:
            json.loads(stream.readline())
            request("qmp_capabilities")
            yield request
        finally:
            # makefile owns another reference to the socket. The yielded closure
            # can outlive this context; close the stream explicitly so QEMU can
            # accept the next control connection.
            stream.close()


def expect_login_prompt(child):
    """Stop immediately when firmware gives up, rather than timing out on login."""
    matched = child.expect([r"login: ", r"No bootable option or device was found\.",
                            r"EFI stub: ERROR: Failed to load initrd: 0x8000000000000009"])
    if matched == 1:
        raise RuntimeError("UEFI firmware could not find a bootable device; inspect the VM console log")
    if matched == 2:
        raise RuntimeError("UEFI ran out of resources loading the initramfs; inspect its size and VM memory")


def memory_mib(installed=False):
    """Diskless live roots need RAM for unpacked APKs as well as the desktop.

    The live root is a tmpfs of three quarters of the machine's memory, which is
    what profiles/mkimg.uflinux.sh asks the bootloader for, and it holds the whole
    desktop plus every package the media installs at boot - the web browser among
    them, since the browser joined the live world. The installer unpacks that same
    set again with the live root as its only scratch space, so the largest package
    on the media decides the floor. At 4 GiB the desktop and the browser left the
    tmpfs 96% full and the browser failed to extract, `No space left on device',
    against a target that still held 7 GiB of free XFS. PowerPC reaches the same
    figure for its own reason, the 64 KiB pages it unpacks small files in. A live
    session that no longer fits is a real failure of the media rather than a
    fixture detail, and docs/installing.md states this as its memory requirement.
    """
    return 512 if installed else 8192


def check_boot_errors(console):
    fatal = ("failed to write database:", "ERROR: System state may be inconsistent:",
             "Out of memory:", "Kernel panic -")
    errors = []
    for line in console.splitlines():
        positions = [line.index(message) for message in fatal if message in line]
        if "ERROR:" in line and "No space left on device" in line:
            positions.append(line.index("ERROR:"))
        if positions:
            errors.append(line[min(positions):].strip())
    if errors:
        raise RuntimeError("Guest boot failed before validation: " + "\n".join(errors))


def wait_for_screen(child, screen, *needles, timeout=None):
    """Read the console until the screen holds every word asked for.

    A program that repaints cells is only understood together with the screen it
    left behind, so a test's words are looked for in the grid, not in the bytes
    the program happened to write."""
    import pexpect
    deadline = time.monotonic() + (child.timeout if timeout is None else timeout)
    while not screen.shows(*needles):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError("The console screen never showed "
                               + " and ".join(repr(needle) for needle in needles)
                               + ". It said:\n" + screen.text())
        if child.expect([pexpect.TIMEOUT, pexpect.EOF], timeout=min(2.0, remaining)) == 1:
            raise pexpect.EOF(None)
        screen.feed(child.before or "")


NEXT_KEY = "\x0e"  # Ctrl-N, the wizard's own Next control


def press_for_screen(child, screen, key, marker, waits):
    """Press one control until the screen shows what it is meant to produce.

    The wizard repaints cells rather than whole screens, so the waits judge the
    grid, and the last run showed why: it counted five arrow keys to reach the
    last control of a page, four arrived, and the Enter that followed pressed Back
    instead, leaving the job an hour on a page it had been told to leave. Asking
    for the page instead of for a number of keys also keeps this independent of how
    many controls a page happens to carry. A key that changes nothing is pressed
    again, which is what a person does when nothing appears to happen, and the
    screen the wizard left behind is what the failure reports.
    """
    stalled = None
    for wait in waits:
        child.send(key)
        try:
            wait_for_screen(child, screen, marker, timeout=wait)
            return
        except RuntimeError as stuck:
            stalled = stuck
    raise RuntimeError(f"The installer showed no {marker!r} for {key!r}") from stalled


def wizard_next(child, screen, marker):
    """Move the wizard on, and name the page that proves it happened.

    Ctrl-N is Next wherever the focus is, so nothing here depends on a page's
    layout, and being one byte, it cannot arrive as half an escape sequence."""
    press_for_screen(child, screen, NEXT_KEY, marker, (120, 600, 600))


def complete_first_boot(child):
    """Create the owner through the serial setup console and enter their shell."""
    screen = ConsoleScreen()
    wait_for_screen(child, screen, "Welcome to UFlinux", "Continue")
    for marker in ("Keyboard layout", "Find a city or time zone", "Scan for networks", "Your name"):
        wizard_next(child, screen, marker)
    for value in ("Alice", "alice", "uflinux-oem", "uflinux-test-password", "uflinux-test-password"):
        child.send("\r\x15" + value + "\t")
    wizard_next(child, screen, "Selected suites")
    wizard_next(child, screen, "Finish setup")
    press_for_screen(child, screen, NEXT_KEY, "Setup complete", (10, 30, 120))
    child.send("\r")
    child.expect(SHELL_PROMPT)
