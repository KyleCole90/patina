"""Gate 1: happy-path POST /api/v1/support_helpers/asset_processor/bulk_resubmit
and /api/v1/support_helpers/asset_processor_discussion/bulk_resubmit (masks #JOB_ID).
Usage: b2b_bulk_diff.py RAILS RUST SETUP_JSON"""
import json, os, re, sys, urllib.error, urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def post(base, path, body, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Domain-Root-Account": str(S["root"])}
    if p:
        h["X-Canvas-Test-Pseudonym"] = str(p)
    req = urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req, timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode(), r.headers

def norm(b):
    return re.sub(r"(Enqueued [A-Za-z0-9 ]+ #)\d+\.\.\.", r"\1N...", b)

cases = [
    ("bulk_resubmit empty assignment", "/api/v1/support_helpers/asset_processor/bulk_resubmit", {"assignment_id": S["empty_asg"]}, S["admin_p"]),
    ("bulk_resubmit_discussion empty topic", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", {"discussion_topic_id": S["disc_topic"]}, S["admin_p"]),
    ("bulk_resubmit_discussion empty course", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", {"course_id": S["course"]}, S["admin_p"]),
]

same = 0
for name, path, body, p in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        st, ct, b, hd = post(base, path, body, p)
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
        res.append((st, ct, norm(b)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", name)
    if not ok:
        print("  rails:", res[0])
        print("  rust :", res[1])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
