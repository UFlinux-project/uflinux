"""Media has to carry a kernel its bootloader can actually load.

Our kernels are compressed containers on every architecture but x86_64, and GRUB's
EFI loader accepts a PE image or a bare ELF, not a container. The profile unpacks
one while it assembles the image, so that step is worth running rather than
reading: mkimage builds its image root out of links, and a decompressor that
refuses a linked input leaves an ISO that stops at the loader menu.
"""
from pathlib import Path
import gzip
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import builder

PROFILE = Path(builder.PROJECT) / "profiles/mkimg.uflinux.sh"
KERNEL = b"MZ" + b"kernel image" * 20


def zstd_frame(payload: bytes) -> bytes:
    """The smallest frame that holds a payload: one raw block, no checksum.

    Same encoding `zstd -c` picks for a small file, minus its checksum: a
    single-segment header whose content size fits in a byte, then a block header
    of last flag, raw type, and size in bits 3 and up.
    """
    assert len(payload) < 256
    return (b"\x28\xb5\x2f\xfd" + bytes([0x20, len(payload)])
            + struct.pack("<I", (len(payload) << 3) | 1)[:3] + payload)


class KernelContainerTests(unittest.TestCase):
    def unwrap(self, payload: bytes):
        """Run the profile's unwrap over a kernel linked into the image root."""
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "boot").mkdir()
            # mkimage assembles the image root with `cp -Lrs`, so the kernel on
            # media is a link into a section directory, not a copy of it.
            source = root / "section-vmlinuz"
            source.write_bytes(payload)
            kernel = root / "boot/vmlinuz-uflinux-aarch64"
            kernel.symlink_to(source)
            script = f". {shlex.quote(str(PROFILE))}\nunwrap_kernel_container \"$1\"\n"
            run = subprocess.run(["sh", "-c", script, "sh", str(kernel)],
                                 capture_output=True, text=True)
            present = sorted(p.name for p in (root / "boot").iterdir())
            return run, present, (kernel.read_bytes() if kernel.is_file() else None)

    def test_gzip_container_is_unpacked_in_place(self):
        run, present, result = self.unwrap(gzip.compress(KERNEL, mtime=0))
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(present, ["vmlinuz-uflinux-aarch64"])
        self.assertEqual(result, KERNEL)

    @unittest.skipUnless(shutil.which("zstd"), "needs a zstd decompressor")
    def test_zstd_container_is_unpacked_in_place(self):
        run, present, result = self.unwrap(zstd_frame(KERNEL[:200]))
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(present, ["vmlinuz-uflinux-aarch64"])
        self.assertEqual(result, KERNEL[:200])

    def test_uncompressed_kernel_is_left_alone(self):
        elf = b"\x7fELF" + KERNEL[2:]
        run, present, result = self.unwrap(elf)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(result, elf)

    def test_container_that_will_not_unpack_fails_the_image(self):
        run, present, _ = self.unwrap(b"\x28\xb5\x2f\xfd" + b"not a frame")
        self.assertNotEqual(run.returncode, 0)
        self.assertEqual(present, ["vmlinuz-uflinux-aarch64"])
        self.assertIn("compressed container", run.stderr)

    def test_media_build_calls_it(self):
        """The unpacker is worthless if create_image_iso stopped calling it."""
        profile = PROFILE.read_text()
        body = profile[profile.index("create_image_iso() {"):]
        self.assertIn('unwrap_kernel_container "$kernel" || return 1', body)


if __name__ == "__main__":
    unittest.main()
