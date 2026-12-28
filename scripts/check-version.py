"""Keep published artifacts, embedded code and tag names in sync."""
import json
import os
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
desktop = root / "apps/desktop"
tauri = desktop / "src-tauri"


def manifest_version(path):
    match = re.search(r'^version = "([^"]+)"', path.read_text(), re.MULTILINE)
    if not match:
        raise SystemExit(f"Missing version in {path}")
    return match[1]


version = manifest_version(root / "Cargo.toml")
for path, value in [
    (tauri / "Cargo.toml", manifest_version(tauri / "Cargo.toml")),
    *[(p, json.loads(p.read_text())["version"])
      for p in [desktop / "package.json", tauri / "tauri.conf.json"]],
]:
    if value != version:
        raise SystemExit(f"{path} has {value}, expected {version}")

for path in [root / "Cargo.lock", tauri / "Cargo.lock"]:
    versions = re.findall(r'^name = "rimless-[^"]+"\nversion = "([^"]+)"',
                          path.read_text(), re.MULTILINE)
    if not versions or set(versions) != {version}:
        raise SystemExit(f"Update Rimless entries in {path} to {version}")

wix = json.loads((tauri / "tauri.conf.json").read_text())["bundle"]["windows"]["wix"]
base, _, suffix = version.partition("-")
expected = f"{base}.{suffix.split('.')[-1]}" if suffix else base
if wix.get("version", base) != expected or not re.fullmatch(r"\d+\.\d+\.\d+(?:\.\d+)?", expected):
    raise SystemExit(f"Expected numeric WiX version {expected}")

ref = os.getenv("GITHUB_REF", "")
if ref.startswith("refs/tags/") and ref != f"refs/tags/v{version}":
    raise SystemExit(f"Expected tag v{version}, got {ref}")
print(f"All Rimless versions match {version}")
