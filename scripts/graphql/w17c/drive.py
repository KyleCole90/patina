"""Runs timeparse/diff.py with this directory's cases.py, and prints after
each Rust response who served it (served.py). Usage: drive.py DIFF_PY ARGS..."""
import os, runpy, sys, urllib.error, urllib.request
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
sys.path.insert(0, os.path.join(here, "../.."))
import cases  # noqa: E402
from served import rust_served  # noqa: E402
sys.modules["cases"] = cases
RUST = sys.argv[4]
counts = {"rust": 0, "rails": 0}
_build = urllib.request.build_opener


class Opener:
    def __init__(self, inner): self.inner = inner

    def open(self, req, *a, **k):
        try:
            r = self.inner.open(req, *a, **k)
        except urllib.error.HTTPError as e:
            r = e
            self._note(req, r)
            raise
        self._note(req, r)
        return r

    def _note(self, req, r):
        if req.full_url.startswith(RUST):
            who = "rust" if rust_served(r.headers) else "rails"
            counts[who] += 1
            print(f"   served={who}")


urllib.request.build_opener = lambda *h: Opener(_build(*h))
sys.argv = sys.argv[1:]
try:
    runpy.run_path(sys.argv[0], run_name="__main__")
finally:
    print(f"served by rust {counts['rust']}, by rails {counts['rails']}")
