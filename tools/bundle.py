#!/usr/bin/env python3
"""Builds neovim-gui.app next to the executable cargo builds (docs/spec.md 「.app (R1.5)」).

macSKK and Karabiner-Elements tell apps apart by bundle ID, so the GUI runs as an .app with
the bundle ID io.github.gitusp.neovim-gui. This script writes nothing outside cargo's output
directory.
"""

import json
import os
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ICON = ROOT / "assets" / "icon" / "AppIcon.icns"

INFO = {
    "CFBundleIdentifier": "io.github.gitusp.neovim-gui",
    "CFBundleExecutable": "neovim-gui",
    "CFBundlePackageType": "APPL",
    "NSHighResolutionCapable": True,
    "CFBundleIconFile": "AppIcon",
    # CC BY 3.0 asks for the author, the license, and its URL with each copy (D26).
    "NSHumanReadableCopyright": (
        "App icon based on the Neovim logo by Jason Long, CC BY 3.0 "
        "(https://creativecommons.org/licenses/by/3.0/)."
    ),
    # R8.1, D42.
    "CFBundleDocumentTypes": [
        {
            "CFBundleTypeName": "File",
            "CFBundleTypeRole": "Editor",
            "LSHandlerRank": "Alternate",
            "LSItemContentTypes": ["public.data"],
        },
    ],
}


def main() -> int:
    # The commit that builds the .app, which nvim and Finder show (R1.10, D64).
    describe = subprocess.run(["git", "describe", "--always", "--dirty"], cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if describe.returncode != 0:
        return 1
    commit = describe.stdout.strip()
    build = [
        "cargo", "build", "--release", "-p", "neovim-gui",
        "--message-format=json-render-diagnostics",
    ]
    env = {**os.environ, "NEOVIM_GUI_COMMIT": commit}
    result = subprocess.run(build, cwd=ROOT, stdout=subprocess.PIPE, text=True, env=env)
    if result.returncode != 0:
        return 1
    # cargo builds one executable for each entry of build.target.
    executables = [
        Path(m["executable"])
        for m in map(json.loads, result.stdout.splitlines())
        if m["reason"] == "compiler-artifact" and m["target"]["kind"] == ["bin"]
    ]
    for executable in executables:
        app = executable.parent / "neovim-gui.app"
        # Start from an empty bundle, so no file from an older build stays in it.
        shutil.rmtree(app, ignore_errors=True)
        macos = app / "Contents" / "MacOS"
        macos.mkdir(parents=True)
        shutil.copy2(executable, macos / "neovim-gui")
        resources = app / "Contents" / "Resources"
        resources.mkdir()
        shutil.copy2(ICON, resources / "AppIcon.icns")
        with open(app / "Contents" / "Info.plist", "wb") as f:
            plistlib.dump({**INFO, "CFBundleShortVersionString": commit}, f)
        if subprocess.run(["codesign", "--force", "--sign", "-", app]).returncode != 0:
            return 1
        print(app)
    return 0


if __name__ == "__main__":
    sys.exit(main())
