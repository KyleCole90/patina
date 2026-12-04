#!/usr/bin/env python3
"""Gate 1 driver for lti-routes: routes-unreg-a's diff.py with this
directory's cases.py. Usage as there."""
import os, sys
_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
import cases  # noqa: F401  (diff.py imports `cases`; this one is found first)
_DIFF = os.path.join(os.path.dirname(_HERE), "routes-unreg-a", "diff.py")
sys.argv[0] = _DIFF
code = open(_DIFF).read().replace("sys.path.insert(0, _HERE)\n", "", 1)
exec(compile(code, _DIFF, "exec"), {"__name__": "__main__", "__file__": _DIFF})
