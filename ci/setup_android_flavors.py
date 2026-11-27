#!/usr/bin/env python3
"""Alias entrypoint delegating to `scripts/ci_setup_android_flavors.py`."""

import pathlib
import runpy

if __name__ == "__main__":
    target = pathlib.Path(__file__).resolve().parents[2] / "scripts" / "ci_setup_android_flavors.py"
    runpy.run_path(str(target), run_name="__main__")
