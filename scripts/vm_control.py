"""Guest console expectations and bounded QEMU control connections."""
import codecs
import contextlib
import json
import re
import socket
import time

# The console prompt the boot tests wait for before sending a command. The
# shipped prompt ends in "❯ " (etc/profile.d/30-uflinux-prompt.sh), but the
# tests also drive shells without that drop-in: the initramfs rescue shell,
# `su`/`ash` before the profile is sourced, and foreign images. Matching all
# of them here keeps a future restyle of the prompt a one-line change.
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


def greeter_button(frame):
    """Locate ReGreet's blue Login control in a QEMU PPM frame."""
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
    """Diskless live roots need RAM for unpacked APKs as well as the desktop."""
    return 512 if installed else 4096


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
