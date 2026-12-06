"""Gate 1: NRPS and PNS reads that save a missing `lti_context_id`
(`Lti::V1p1::Asset.opaque_identifier_for`). Fixture: lti-tail2's
nrps_setup.rb, which sets every id; before each server's request this
clears the ids the case reads, so both servers save them.
Usage: RAILS RUST SETUP_JSON  (CANVAS_DB=canvas_test_$SLOT)"""
import json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
import gate
import dbchanges as d

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
N = "/api/lti/courses/{course}/names_and_roles"
H = "/api/lti/notice-handlers/{tool}"

clear = {}  # case name -> function(side setup) -> SQL


def users(w):
    return ",".join(str(w[k]) for k in sorted(w) if k[0] == "u" and k[1:].isdigit())


clear["course unsaved"] = lambda w: f"UPDATE courses SET lti_context_id = NULL WHERE id = {w['course']};"
clear["users unsaved"] = lambda w: f"UPDATE users SET lti_context_id = NULL WHERE id IN ({users(w)});"
clear["both unsaved, page 2"] = lambda w: clear["course unsaved"](w) + clear["users unsaved"](w)
clear["both unsaved, role filter"] = clear["both unsaved, page 2"]
clear["PNS index, account unsaved"] = lambda w: f"UPDATE accounts SET lti_context_id = NULL WHERE id = {w['root']};"
clear["PNS update, account unsaved"] = clear["PNS index, account unsaved"]

cases = [
    ("course unsaved", "GET", N, None, "tok"),
    ("users unsaved", "GET", N, None, "tok"),
    ("both unsaved, page 2", "GET", N + "?limit=2&page=2", None, "tok"),
    ("both unsaved, role filter", "GET", N + "?role=x", None, "tok"),
    ("PNS index, account unsaved", "GET", H, None, "pns"),
    ("PNS update, account unsaved", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": ""}, "pns"),
]

current = {}
real_mark = d.mark


def mark():
    # gate.run marks before each server's request, Rails first
    side = ("rails", "rust")[current["calls"] % 2]
    current["calls"] += 1
    d.psql(clear[current["name"]](S[side]))
    return real_mark()


d.mark = mark
ok = True
for c in cases:
    current.update(name=c[0], calls=0)
    ok &= gate.run([c], RAILS, RUST, S)
# restore ids so other gates' reads don't write
for side in ("rails", "rust"):
    w = S[side]
    d.psql(f"UPDATE courses SET lti_context_id = '{w['ctx']}' WHERE id = {w['course']};"
           f"UPDATE accounts SET lti_context_id = '{w['acctx']}' WHERE id = {w['root']};"
           + "".join(f"UPDATE users SET lti_context_id = '{w['opq' + k[1:]]}' WHERE id = {w[k]};"
                     for k in w if k[0] == "u" and k[1:].isdigit()))
sys.exit(0 if ok else 1)
