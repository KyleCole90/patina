"""Shared by the module-progression gate 1 diffs: grading-callbacks' gate.run
with body times masked and the fixture tokens' secrets masked."""
import os, re, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "grading-callbacks"))
import gate
_namer = gate.namer
# values each server writes for itself
SUBS = [
    # both servers answer with their own wall clock: times in bodies compare as TIME
    (r'"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"', '"TIME"'),
    # a quiz's assignment submission body stamps the wall clock
    (r"(quiz: \w+, score: [\d.]+, time: )\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC", r"\1TIME"),
    # a new row's id leads its JSON (`{"id":775,"created_at"`)
    (r'^\{"id":\d+,"created_at"', '{"id":NEW,"created_at"'),
    # the WAL position a materialized-view job records
    (r":xlog_location: [0-9A-F]+/[0-9A-F]+", ":xlog_location: LSN"),
    # an entry author's `anonymous_id` is their user id in base 36
    (r'"anonymous_id":"\w+"', '"anonymous_id":"B36"'),
    # seconds since the setup started each server's quiz submission
    (r'"time_spent":\d+', '"time_spent":N'),
    # a new submission comment's id
    (r'"submission_comments":\[\{"id":\d+', '"submission_comments":[{"id":NEW'),
    # a topic stream item's latest entries, which an earlier case created
    (r"(?m)^(- id: )\d+$", r"\1ENTRY"),
    # a quiz submission's validation_token
    (r'"validation_token":"\w+"', '"validation_token":"TOKEN"'),
    (r"(?m)^(validation_token: )\w+$", r"\1TOKEN"),
]
def namer(w):
    ints, text = _namer(w)
    def masked(t):
        t = text(t)
        for pat, rep in SUBS:
            t = re.sub(pat, rep, t)
        return t
    return ints, masked
gate.namer = namer
# per-server secrets of the fixture's tokens (last_used_at is the write)
# and quiz_data, whose answer ids each fixture quiz generates at random
MASK = ("crypted_token", "crypted_refresh_token", "token_hint", "quiz_data")
def run_cases(cases, rails, rust, setup, extra_names=None):
    return gate.run(cases, rails, rust, setup, mask_cols=MASK, extra_names=extra_names)
