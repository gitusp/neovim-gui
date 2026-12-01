#!/usr/bin/env python3
"""Builds target/release/neovim-gui.app (docs/spec.md 「.app (R1.5)」).

macSKK and Karabiner-Elements tell apps apart by bundle ID, so the GUI runs as an .app with
the bundle ID io.github.gitusp.neovim-gui. This script writes nothing outside target/.
"""

import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RELEASE = ROOT / "target" / "release"
APP = RELEASE / "neovim-gui.app"

INFO = {
    "CFBundleIdentifier": "io.github.gitusp.neovim-gui",
    "CFBundleExecutable": "neovim-gui",
    "CFBundlePackageType": "APPL",
    "NSHighResolutionCapable": True,
}


def main() -> int:
    build = ["cargo", "build", "--release", "-p", "neovim-gui"]
    if subprocess.run(build, cwd=ROOT).returncode != 0:
        return 1
    # Start from an empty bundle, so no file from an older build stays in it.
    shutil.rmtree(APP, ignore_errors=True)
    macos = APP / "Contents" / "MacOS"
    macos.mkdir(parents=True)
    shutil.copy2(RELEASE / "neovim-gui", macos / "neovim-gui")
    with open(APP / "Contents" / "Info.plist", "wb") as f:
        plistlib.dump(INFO, f)
    print(APP)
    return 0


if __name__ == "__main__":
    sys.exit(main())
