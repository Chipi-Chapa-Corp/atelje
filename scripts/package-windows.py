#!/usr/bin/env python3
import os
import pathlib
import shutil
import subprocess
import tomllib

root = pathlib.Path(__file__).resolve().parent.parent
os.chdir(root)
stage = root / "dist" / "windows"
if stage.exists():
    shutil.rmtree(stage)
stage.mkdir(parents=True)

target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
exe = target / "release" / "atelje.exe"
shutil.copyfile(exe, stage / "atelje.exe")
shutil.copyfile(root / "LICENSE", stage / "LICENSE")

version = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
output = subprocess.check_output([str(stage / "atelje.exe"), "--version"], text=True).strip()
if output != f"Atelje {version}":
    raise RuntimeError(f"Unexpected executable version: {output!r}")

commands = []
for path in sorted(stage.rglob("*")):
    if path.is_file():
        relative = str(path.relative_to(stage)).replace("/", "\\")
        commands.append(f'Delete "$INSTDIR\\{relative}"')
for path in sorted((p for p in stage.rglob("*") if p.is_dir()), key=lambda p: len(p.parts), reverse=True):
    relative = str(path.relative_to(stage)).replace("/", "\\")
    commands.append(f'RMDir "$INSTDIR\\{relative}"')
(root / "dist" / "windows-uninstall.nsh").write_text("\n".join(commands) + "\n", encoding="utf-8")
