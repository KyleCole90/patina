#!/usr/bin/env python3
"""courses-a's diff.py with grading-a's case sets (cases.py here)."""
import os, runpy, sys
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
import cases  # noqa: F401  (diff.py's `import cases` finds this module)
runpy.run_path(os.path.join(os.path.dirname(_HERE), "courses-a", "diff.py"), run_name="__main__")
