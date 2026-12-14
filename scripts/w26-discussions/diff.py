"""Run the shared discussion HTTP and public-schema diff with this wave's cases."""
import runpy
from pathlib import Path

import cases  # Keep this module loaded when the driver imports its case list.

runpy.run_path(str(Path(__file__).resolve().parents[1] / "w25-discussions" / "diff.py"))
