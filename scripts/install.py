#!/usr/bin/env python3
"""Install a staged Devcroft bundle into an explicit application directory."""

import argparse
import json
import os
import plistlib
import shutil
import sys
import tempfile
from pathlib import Path

APP_ID = "com.croftkind.devcroft"
MACOS = sys.platform == "darwin"
APP_NAME = "Devcroft.app" if MACOS else "devcroft"


def require_app(app: Path) -> None:
    if app.is_symlink() or not app.is_dir():
        raise ValueError(f"Expected a Devcroft bundle at {app}")
    if MACOS:
        with (app / "Contents/Info.plist").open("rb") as file:
            identity = plistlib.load(file).get("CFBundleIdentifier")
        helper = app / "Contents/MacOS/devcroft-host"
    else:
        identity = json.loads((app / "nsh/app.json").read_text()).get("id")
        helper = app / "devcroft-host"
    if identity != APP_ID or helper.is_symlink() or not helper.is_file():
        raise ValueError(f"Bundle is missing the Devcroft identity or bundled host: {app}")


def install(prefix: Path, source: Path) -> None:
    require_app(source)
    target = prefix / APP_NAME
    if os.path.lexists(target):
        require_app(target)
    prefix.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".devcroft-", dir=prefix) as stage:
        replacement = Path(stage) / "replacement"
        previous = Path(stage) / "previous"
        shutil.copytree(source, replacement, symlinks=True)
        if target.exists():
            target.rename(previous)
        try:
            replacement.rename(target)
        except OSError:
            if previous.exists():
                previous.rename(target)
            raise


def uninstall(prefix: Path) -> None:
    target = prefix / APP_NAME
    if os.path.lexists(target):
        require_app(target)
        shutil.rmtree(target)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "uninstall"])
    parser.add_argument("prefix", type=Path)
    parser.add_argument("bundle", type=Path, nargs="?")
    args = parser.parse_args()
    if not args.prefix.is_absolute():
        parser.error("the install directory must be absolute")
    try:
        if args.action == "install" and args.bundle is not None:
            install(args.prefix.resolve(), args.bundle)
        elif args.action == "uninstall" and args.bundle is None:
            uninstall(args.prefix.resolve())
        else:
            parser.error("install requires a staged bundle and uninstall takes only the install directory")
    except (OSError, ValueError) as error:
        parser.exit(1, f"Devcroft install: {error}\n")


if __name__ == "__main__":
    main()
