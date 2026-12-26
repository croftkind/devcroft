import json
import plistlib
import tempfile
import unittest
from pathlib import Path

from install import APP_ID, APP_NAME, MACOS, install, uninstall

HELPER = "Contents/MacOS/devcroft-host" if MACOS else "devcroft-host"


def bundle(path: Path, identity=APP_ID, version=b"original"):
    metadata = path / ("Contents/Info.plist" if MACOS else "nsh/app.json")
    metadata.parent.mkdir(parents=True)
    if MACOS:
        metadata.write_bytes(plistlib.dumps({"CFBundleIdentifier": identity}))
    else:
        metadata.write_text(json.dumps({"id": identity}))
    helper = path / HELPER
    helper.parent.mkdir(parents=True, exist_ok=True)
    helper.write_bytes(version)
    return path


class InstallTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.prefix = self.root / "apps"
        self.target = self.prefix / APP_NAME
        self.source = bundle(self.root / "source" / APP_NAME)

    def test_install_upgrade_and_uninstall_preserve_data(self):
        state = self.root / "devcroft" / "host-id"
        state.parent.mkdir()
        state.write_bytes(b"persistent")
        install(self.prefix, self.source)
        self.assertEqual((self.target / HELPER).read_bytes(), b"original")
        install(self.prefix, bundle(self.root / "upgrade" / APP_NAME, version=b"upgrade"))
        self.assertEqual((self.target / HELPER).read_bytes(), b"upgrade")
        uninstall(self.prefix)
        self.assertFalse(self.target.exists())
        self.assertEqual(state.read_bytes(), b"persistent")

    def assert_target_protected(self):
        with self.assertRaises(ValueError):
            install(self.prefix, self.source)
        with self.assertRaises(ValueError):
            uninstall(self.prefix)
        self.assertTrue(self.target.exists())

    def test_foreign_bundle_is_protected(self):
        bundle(self.target, identity="org.example.other")
        self.assert_target_protected()

    def test_symlink_is_protected(self):
        self.prefix.mkdir()
        self.target.symlink_to(self.source, target_is_directory=True)
        self.assert_target_protected()
        self.assertTrue(self.target.is_symlink())

    def test_missing_host_is_rejected(self):
        (self.source / HELPER).unlink()
        with self.assertRaises(ValueError):
            install(self.prefix, self.source)
        self.assertFalse(self.target.exists())


if __name__ == "__main__":
    unittest.main()
