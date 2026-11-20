import hashlib
import json
import os
import plistlib
import tempfile
import unittest
from pathlib import Path

from preview_install import APP_NAME, MACOS, PREVIEW_ID, install, uninstall


def write(path: Path, contents: bytes) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(contents)
    return path


class PreviewInstallTest(unittest.TestCase):
    def test_install_upgrade_and_uninstall_preserve_stable_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            prefix = root / "Applications"
            state = root / "devcroft-next-data"
            old_bundle = write(prefix / "Devcroft.app/Contents/Info.plist", b"stable bundle")
            old_binary = write(root / "bin/devcroft-stable", b"stable binary")
            old_link = old_binary.with_name("devcroft")
            old_link.symlink_to(old_binary)
            old_launcher = write(prefix / "devcroft.desktop", b"stable launcher")
            old_data = write(root / "devcroft-data/device.json", b"stable data")
            next_id = write(state / "host-id", b"preview persists")
            records = [old_bundle, old_binary, old_launcher, old_data, next_id]
            snapshot = [hashlib.sha256(path.read_bytes()).digest() for path in records]

            for version in (b"original", b"upgrade"):
                source = root / version.decode() / APP_NAME
                if MACOS:
                    write(source / "Contents/Info.plist",
                          plistlib.dumps({"CFBundleIdentifier": PREVIEW_ID}))
                    helper = "Contents/MacOS/devcroft-next-host"
                else:
                    write(source / "nsh/app.json", json.dumps({"id": PREVIEW_ID}).encode())
                    helper = "devcroft-next-host"
                write(source / helper, version)
                install(prefix, source)
                self.assertEqual((prefix / APP_NAME / helper).read_bytes(), version)

            uninstall(prefix)
            self.assertFalse((prefix / APP_NAME).exists())
            self.assertEqual(snapshot, [hashlib.sha256(path.read_bytes()).digest() for path in records])
            self.assertEqual(os.readlink(old_link), str(old_binary))

    def test_uninstall_rejects_a_foreign_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            stable = root / "Devcroft.app"
            stable.mkdir()
            (root / APP_NAME).symlink_to(stable, target_is_directory=True)
            with self.assertRaises(ValueError):
                uninstall(root)
            self.assertTrue(stable.is_dir())


if __name__ == "__main__":
    unittest.main()
