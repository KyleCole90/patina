#!/usr/bin/env python3
"""courses-a's diff.py with this directory's cases.py."""
import importlib.util, os, runpy, sys
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("cases", os.path.join(here, "cases.py"))
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
sys.modules["cases"] = mod
target = os.path.join(here, "..", "courses-a", "diff.py")
sys.argv[0] = target
runpy.run_path(target, run_name="__main__")
