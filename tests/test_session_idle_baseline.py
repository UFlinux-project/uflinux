import importlib.util
from pathlib import Path
import tempfile
import unittest


spec = importlib.util.spec_from_file_location('session_idle_baseline',
    Path(__file__).resolve().parents[1] / 'tests/session-idle-baseline.py')
baseline = importlib.util.module_from_spec(spec)
spec.loader.exec_module(baseline)

# One read of a reference VM's file, with one hrtimer on the high-resolution
# base and one classic timer, the two forms the kernel prints entries in.
TIMER_LIST = """Timer List Version:\tv0.11
HRTIMER Timer List:
 clock 0:
  .get_clock        : hrtimer_get_softexpires_time+0x0/0x30
  .now              :  260178950000 nsecs
  .active           :          1
 cpu=0 clock=(none)
 cpu=0 clock 0 (nohr)
 #0: 0xffff8e8e41b5a400, function: process_timeout+0x0/0x30
 # expires at 260222070000-260222070000 nsecs [in 43120 to 43120 nsecs]
 cpu=0 clock 1 (hr)
 #1: 0xffff8e8e41b5a800, .hrtimer_wakeup, S:0x0000000000000080
 # expires at 260322070000-260322070000 nsecs [in 143120 to 143120 nsecs]
 Tick Device: mode:     1
Clock Event Device: lapic
"""


class PendingTimersTests(unittest.TestCase):
    def write(self, text):
        handle = tempfile.NamedTemporaryFile('w', suffix='.timer_list', delete=False)
        handle.write(text)
        handle.close()
        self.addCleanup(Path(handle.name).unlink)
        return Path(handle.name)

    def test_counts_both_entry_forms(self):
        self.assertEqual(baseline.pending_timers(self.write(TIMER_LIST)), 2)

    def test_absent_entries_are_no_figure(self):
        """A file the reader no longer recognises is not a kernel with no timers."""
        self.assertIsNone(baseline.pending_timers(self.write('Timer List Version: v0.12\n')))

    def test_missing_file_is_no_figure(self):
        self.assertIsNone(baseline.pending_timers(Path('/proc/uflinux-no-such-file')))


if __name__ == '__main__':
    unittest.main()
