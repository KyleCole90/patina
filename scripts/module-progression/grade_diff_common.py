"""Shared by the module-progression gate 1 diffs: grading-callbacks' gate.run
with body times masked and the fixture tokens' secrets masked."""
import os, re, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "grading-callbacks"))
import gate
_namer = gate.namer
def namer(w):
    ints, text = _namer(w)
    # both servers answer with their own wall clock: times in bodies compare as TIME
    return ints, lambda t: re.sub(r'"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"', '"TIME"', text(t))
gate.namer = namer
# per-server secrets of the fixture's tokens (last_used_at is the write)
MASK = ("crypted_token", "crypted_refresh_token", "token_hint")
def run_cases(cases, rails, rust, setup):
    return gate.run(cases, rails, rust, setup, mask_cols=MASK)
