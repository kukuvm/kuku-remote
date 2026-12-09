#!/usr/bin/env python3
"""Alias entrypoint delegating to `scripts/ci_setup_android_flavors.py`."""

import pathlib
import runpy

if __name__ == "__main__":
    here = pathlib.Path(__file__).resolve()
    for parent in (here.parents[1], here.parents[2]):
        cand = parent / "scripts" / "ci_setup_android_flavors.py"
        if cand.is_file():
            runpy.run_path(str(cand), run_name="__main__")
            break
    else:
        raise SystemExit("Could not locate scripts/ci_setup_android_flavors.py")
