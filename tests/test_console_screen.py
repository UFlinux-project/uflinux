"""The boot tests judge a text-mode screen, so the screen model is worth testing."""
import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from vm_control import ConsoleScreen


def at(row, column, text):
    """The bytes of a program that writes text at one place in its own screen."""
    return f"\x1b[{row};{column}H".encode() + text.encode()


class ConsoleScreenTests(unittest.TestCase):
    def setUp(self):
        self.screen = ConsoleScreen(rows=6, cols=40)

    def test_a_repaint_that_reuses_cells_reads_as_the_new_screen(self):
        # A program that diffs frames sends only the cells that changed, so the
        # bytes of two screens hold the words of both. The welcome screen's label
        # is still in the stream, and the keyboard step is what is on the display.
        stream = at(2, 2, "Language / Jazyk  < English >") + at(1, 2, "Open Live Shell")
        stream += at(2, 2, "Keyboard layout") + at(1, 2, "        ")
        self.screen.feed(stream)
        self.assertTrue(self.screen.shows("Keyboard layout"))
        self.assertFalse(self.screen.shows("Language / Jazyk"))
        self.assertFalse(self.screen.shows("Open Live Shell"))

    def test_a_word_spread_over_runs_is_still_one_word(self):
        # A label drawn as separately styled runs reaches the screen with the
        # padding of both around it, which a test should not have to know.
        self.screen.feed(at(3, 5, "Keyboard") + at(3, 15, "layout"))
        self.assertTrue(self.screen.shows("Keyboard layout"))

    def test_a_programs_own_screen_starts_blank(self):
        self.screen.feed(at(1, 1, "boot messages nobody has to read"))
        self.screen.feed(b"\x1b[?1049h" + at(4, 1, "Install UFLinux"))
        self.assertTrue(self.screen.shows("Install UFLinux"))
        self.assertFalse(self.screen.shows("boot messages"))

    def test_erasing_and_the_cursor_are_followed(self):
        self.screen.feed(at(1, 1, "first line that stays"))
        self.screen.feed(at(3, 1, "throwaway"))
        self.screen.feed(b"\x1b[3;1H\x1b[K")
        self.assertTrue(self.screen.shows("first line"))
        self.assertFalse(self.screen.shows("throwaway"))
        self.screen.feed(at(2, 1, "second"))
        self.screen.feed(b"\x1b[1L")
        lines = self.screen.text().splitlines()
        self.assertEqual(lines[1], "")
        self.assertTrue(lines[2].startswith("second"))
        self.screen.feed(b"\x1b[1M")
        self.assertTrue(self.screen.text().splitlines()[1].startswith("second"))

    def test_text_wraps_and_the_screen_scrolls(self):
        self.screen.feed(at(1, 1, "x" * 45))
        self.assertEqual(self.screen.text().splitlines()[1], "xxxxx")
        self.screen.feed(at(6, 1, "oldest line") + b"\r\nnewest")
        lines = self.screen.text().splitlines()
        self.assertEqual(lines[4], "oldest line")
        self.assertEqual(lines[5], "newest")

    def test_a_character_split_across_reads_is_one_character(self):
        encoded = "›".encode()
        self.screen.feed(at(1, 1, "label "))
        self.screen.feed(encoded[:1])
        self.screen.feed(encoded[1:] + b" next")
        self.assertTrue(self.screen.shows("label › next"))

    def test_an_operating_system_command_does_not_stop_the_drawing(self):
        self.screen.feed(b"\x1b]0;window title\x07" + at(1, 1, "drawn afterwards"))
        self.assertTrue(self.screen.shows("drawn afterwards"))


if __name__ == "__main__":
    unittest.main()
