"""Gate 1 (wave 22): AGS score params of other types, iso8601
timestamps, and line item extensions that aren't a hash.
Usage: ags_diff.py RAILS RUST SETUP_JSON (CANVAS_DB=canvas_test_$SLOT)"""
import json, os, re, sys, urllib.error, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lti-tail2"))
sys.path.insert(0, os.path.join(HERE, ".."))
sys.path.insert(0, os.path.join(HERE, "..", "lti-tools"))
import dbchanges as d
import gate_db
from gate import ERROR_MASK, RANDOM, mask_error_reports
from served import rust_served

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
DB = os.environ.get("CANVAS_DB", "canvas_test_3")
REDIS_DB = int(os.environ.get("REDIS_DB", "4"))
W = S["rails"]
L = "/api/lti/courses/{course}/line_items"
EXT = "https://canvas.instructure.com/lti/submission"
UUIDISH = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")

CONTENT_ITEMS = [
    {
        "type": "file",
        "url": "https://getsamplefiles.com/download/txt/sample-1.txt",
        "title": "sample1.txt",
        "media_type": "text/html",
    },
    {
        "type": "not",
        "url": "https://getsamplefiles.com/download/txt/sample-1.txt",
        "title": "notAFile.txt",
    },
]

def base(user_key, sec, **kw):
    b = {
        "userId": W[user_key],
        "activityProgress": "Completed",
        "gradingProgress": "FullyGraded",
        "timestamp": f"2026-12-02T12:00:{sec:02d}.000Z",
    }
    b.update(kw)
    return b

cases = [
    ("blank activityProgress", "POST", L + "/{li}/scores", base("us2", 1, activityProgress=""), "tok"),
    ("false timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=False), "tok"),
    ("blank timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=""), "tok"),
    ("int timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=5), "tok"),
    ("list timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp=["x"]), "tok"),
    ("unparseable timestamp", "POST", L + "/{li}/scores", base("us2", 1, timestamp="soonish"), "tok"),
    ("submission string", "POST", L + "/{li}/scores", base("us2", 2, submission="x"), "tok"),
    ("submission list", "POST", L + "/{li}/scores", base("us2", 2, submission=["x"]), "tok"),
    ("submission int", "POST", L + "/{li}/scores", base("us2", 2, submission=3), "tok"),
    ("extension string", "POST", L + "/{li}/scores", base("us2", 2, **{EXT: "x"}), "tok"),
    ("extension submitted_at int", "POST", L + "/{li}/scores", base("us2", 2, **{EXT: {"submitted_at": 5}}), "tok"),
    ("submittedAt false then ext", "POST", L + "/{li}/scores",
     base("us2", 3, submission={"submittedAt": False}, **{EXT: {"submitted_at": "2026-12-01T11:55:00Z"}}), "tok"),
    ("submittedAt local", "POST", L + "/{li}/scores", base("us2", 4, submission={"submittedAt": "2026-12-01T11:00:00"}), "tok"),
    ("local timestamp", "POST", L + "/{li}/scores", base("us", 5, timestamp="2026-12-02T12:30:00", scoreGiven=4, scoreMaximum=10), "tok"),
    ("basic timestamp", "POST", L + "/{li}/scores", base("us", 6, timestamp="20261202T130000Z", scoreGiven=5, scoreMaximum=10), "tok"),
    ("older timestamp", "POST", L + "/{li}/scores", base("us", 7, timestamp="2026-12-01T00:00:00Z"), "tok"),
    ("no token", "POST", L + "/{li}/scores", base("us2", 9, timestamp=5), None),
    ("results extra (string extensions)", "GET", L + "/{extra}/results", None, "tok"),
    ("line item extra", "GET", L + "/{extra}", None, "tok"),
    ("update made label", "PUT", L + "/{made2}", {"label": "renamed", "scoreMaximum": 6}, "tok"),
    ("update made tag only", "PUT", L + "/{made2}", {"tag": "tg"}, "tok"),
    ("destroy made", "DELETE", L + "/{made}", None, "tok"),
    ("show made after", "GET", L + "/{made}", None, "tok"),
    ("index after", "GET", L, None, "tok"),
]

def norm_text(t):
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":ID', t)
    t = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"TIME"', t)
    t = re.sub(r"(?m)^(lti_user_id|anonymous_id|lti_context_id|uuid): \S+$", r"\1: RANDOM", t)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
    # the Mime::Type's `hash` is per Ruby process (Rust writes 0)
    t = re.sub(r"(?m)^(\s*hash: )-?\d+$", r"\1HASH", t)
    return re.sub(r"'UUID'", "UUID", UUIDISH.sub("UUID", t))

def walk(x):
    if isinstance(x, str):
        return norm_text(x)
    if isinstance(x, list):
        return [walk(v) for v in x]
    if isinstance(x, dict):
        return {k: walk(v) for k, v in x.items()}
    return x

def request(base_url, method, path, body, tok):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json"}
    if tok:
        h["Authorization"] = "Bearer " + tok
    req = urllib.request.Request(base_url + path, data=json.dumps(body).encode(), headers=h, method=method)
    try:
        r = urllib.request.urlopen(req, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Cache-Control"), r.headers.get("Link"), r.read().decode(), r.headers

same = 0
for name, method, path_tpl, body, tok_key in cases:
    path = path_tpl.format(**W)
    tok = W.get(tok_key, tok_key) if tok_key else None
    snap = gate_db.snapshot(DB)
    res, writes = [], []
    served = "rails"
    for base_url, side in ((RAILS, "rails"), (RUST, "rust")):
        gate_db.restore(DB, snap, REDIS_DB)
        x = d.mark()
        st, ct, cc, link, b, hdrs = request(base_url, method, path, body, tok)
        ch = d.changes(x)
        mask_error_reports(ch)
        if side == "rust":
            served = "rust" if rust_served(hdrs) else "proxy"
        res.append((st, ct, cc, str(link), norm_text(b)))
        norm = d.normalize(ch, {}, mask_cols=ERROR_MASK + RANDOM)
        writes.append(walk(norm))
    # Leave DB in the post-case state so subsequent stateful cases chain naturally
    diffs = d.diff(writes[0], writes[1])
    ok = res[0] == res[1] and not diffs
    same += ok
    print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, res[0][4][:120], "| writes:", ",".join(sorted(writes[0])) or "-")
    if res[0] != res[1]:
        print("  rails", res[0])
        print("  rust ", res[1])
    for line in diffs[:25]:
        print("   ", line)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
