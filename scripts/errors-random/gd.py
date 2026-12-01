#!/usr/bin/env python3
"""Gate 1: PUT a graded topic with delayed_post_at/lock_at and assignment unlock_at/lock_at
(discussion_topics_api_spec "nulls availability dates"). a=Rails, b=Rust, same request bodies."""
import datetime, json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
iso = lambda d: (now + datetime.timedelta(days=d)).strftime("%Y-%m-%dT%H:%M:%SZ")
def fetch(base, path, pid, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(pid)}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT"))
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    try:
        j = json.loads(b)
        def walk(x):
            if isinstance(x, dict):
                for k in list(x):
                    if k in ("id", "assignment_id", "updated_at", "created_at", "posted_at", "last_reply_at", "url", "html_url", "context_code") or k.endswith("_url"):
                        x[k] = "M"
                    else: walk(x[k])
            elif isinstance(x, list):
                for v in x: walk(v)
        walk(j); b = json.dumps(j, sort_keys=True)
    except Exception: pass
    b = re.sub(r"\"(lti_context_id|secure_params|anonymous_id)\": \"[^\"]*\"", r"\"\1\": \"L\"", re.sub(r"teacher[ab]", "teacher", b))
    return r.status, re.sub(r"\b\d{4,}\b", "N", b)
cases = [
    ("assignment dates null the topic's", "tp", {"delayed_post_at": iso(-14), "lock_at": iso(-7), "assignment[unlock_at]": iso(7), "assignment[lock_at]": iso(14)}),
    ("nil assignment dates", "tp", {"delayed_post_at": iso(-14), "lock_at": iso(-7), "assignment[unlock_at]": "", "assignment[lock_at]": ""}),
    ("student refused", "sp", {"delayed_post_at": iso(-14), "assignment[unlock_at]": iso(7)}),
]
n = ok = 0
for label, who, form in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        res[side] = fetch(base, f"/api/v1/courses/{d['course']}/discussion_topics/{d['topic']}", d[who], form)
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        a, b = res["a"][1], res["b"][1]
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("  rails:", a[max(0, i - 100):i + 150]); print("  rust: ", b[max(0, i - 100):i + 150])
print(f"{ok}/{n} identical")
for side in "ab": print("IDS", side, s["sides"][side]["user"], s["sides"][side]["course"])
