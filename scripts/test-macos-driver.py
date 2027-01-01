#!/usr/bin/env python3
"""Compatibility entry point for existing local commands."""
import runpy
from pathlib import Path

if __name__ == "__main__":
    runpy.run_path(str(Path(__file__).resolve().parents[1] / "tests/system/macos/driver.py"), run_name="__main__")
