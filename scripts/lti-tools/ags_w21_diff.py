"""Gate 1 (wave 21): AGS scores content_items, reset/preserve score,
PendingManual, prioritize_non_tool_grade, HTML body sanitization, and auth.
Usage: ags_w21_diff.py RAILS RUST SETUP_JSON (CANVAS_DB=canvas_test_$SLOT)"""
import json, os, re, sys, urllib.error, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lti-tail2"))
sys.path.insert(0, os.path.join(HERE, ".."))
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
    # 1. content_items + reset_score (scoreGiven nil) + submitted_at
    ("content_items file+not reset score", "POST", L + "/{li}/scores",
     base("us2", 1, **{EXT: {"content_items": CONTENT_ITEMS, "submitted_at": "2026-12-01T11:55:00.000Z"}}), "tok"),
    # 2. follow-up external_tool clears attachments, reset_score
    ("follow-up external_tool reset score", "POST", L + "/{li}/scores",
     base("us2", 2, **{EXT: {"submission_type": "external_tool"}}), "tok"),
    # 3. grade us2 with score 8/10 first
    ("grade us2 8/10", "POST", L + "/{li}/scores",
     base("us2", 3, scoreGiven=8, scoreMaximum=10), "tok"),
    # 4. preserve_score=true keeps score 8
    ("preserve_score true keeps score", "POST", L + "/{li}/scores",
     base("us2", 4, **{EXT: {"preserve_score": True, "new_submission": False}}), "tok"),
    # 5. prioritize_non_tool_grade=true keeps existing score
    ("prioritize_non_tool_grade keeps score", "POST", L + "/{li}/scores",
     base("us2", 5, scoreGiven=3, scoreMaximum=10, **{EXT: {"prioritize_non_tool_grade": True, "new_submission": False}}), "tok"),
    # 6. reset_score clears existing score to nil
    ("reset_score clears existing score", "POST", L + "/{li}/scores",
     base("us2", 6, **{EXT: {"new_submission": False}}), "tok"),
    # 7. PendingManual sets workflow_state = pending_review
    ("PendingManual sets pending_review", "POST", L + "/{li}/scores",
     base("us2", 7, activityProgress="Submitted", gradingProgress="PendingManual",
          **{EXT: {"new_submission": False}}), "tok"),
    # 8. online_text_entry with HTML sanitized via CanvasSanitize
    ("online_text_entry html sanitized", "POST", L + "/{li}/scores",
     base("us", 8, scoreGiven=9, scoreMaximum=10,
          **{EXT: {"submission_type": "online_text_entry", "submission_data": "<p>hi</p><script>bad()</script>"}}), "tok"),
    # 9. unauthorized / wrong scope / non-student
    ("no token 401", "POST", L + "/{li}/scores", base("us2", 9), None),
    ("read-only scope 401", "POST", L + "/{li}/scores", base("us2", 10), "ro"),
    ("stranger user 422", "POST", L + "/{li}/scores", base("stranger", 11), "tok"),
]

def norm_text(t):
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":ID', t)
    t = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"TIME"', t)
    t = re.sub(r"(?m)^(lti_user_id|anonymous_id|lti_context_id|uuid): \S+$", r"\1: RANDOM", t)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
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
