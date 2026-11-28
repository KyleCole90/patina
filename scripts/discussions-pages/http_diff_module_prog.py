#!/usr/bin/env python3
"""Gate 1 for context_module_action(:read): sends the same sequence to Rails (as student1) and Rust (as student2) and compares the responses; the .sh compares the resulting context_module_progressions rows."""
import json, re, subprocess, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]
t1, t2, t3 = s["t1_id"], s["t2_id"], s["t3_id"]
p1_url = s["p1_url"]
m1, m2, m3 = s["m1_id"], s["m2_id"], s["m3_id"]


def req(base, method, path, who, accept="text/html"):
    h = {
        "Host": "www.example.com",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    r_obj = urllib.request.Request(base + path, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", "replace")


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in list(env):
        if k.startswith("current_user") or k in ("JWT", "discussion_cache_key", "user_cache_key", "DISCUSSION", "WIKI_PAGE"):
            env.pop(k, None)
    return env


CASES = [
    ("disc_show_must_view", "GET", f"/courses/{c}/discussion_topics/{t1}", "text/html"),
    ("disc_show_unlocked_prereq", "GET", f"/courses/{c}/discussion_topics/{t2}", "text/html"),
    ("disc_show_no_req", "GET", f"/courses/{c}/discussion_topics/{t3}", "text/html"),
    ("disc_mark_read_api", "PUT", f"/api/v1/courses/{c}/discussion_topics/{t1}/read", "application/json"),
    ("disc_mark_all_read_api", "PUT", f"/api/v1/courses/{c}/discussion_topics/{t1}/read_all", "application/json"),
    ("wiki_show_must_view", "GET", f"/courses/{c}/pages/{p1_url}", "text/html"),
    ("wiki_api_show_must_view", "GET", f"/api/v1/courses/{c}/pages/{p1_url}", "application/json"),
]

ok = 0
for name, method, path, accept in CASES:
    sa, ba = req(rails, method, path, "student1", accept)
    sb, bb = req(rust, method, path, "student2", accept)
    diffs = []
    if sa != sb:
        diffs.append(f"status {sa} != {sb}")
    if accept == "text/html":
        ea, eb = extract_env(ba), extract_env(bb)
        if ea != eb:
            ka, kb = set(ea or {}), set(eb or {})
            diffs.append(f"ENV only_rails={sorted(ka-kb)} only_rust={sorted(kb-ka)} val_diffs={[k for k in sorted(ka&kb) if ea[k]!=eb[k]]}")
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, sa, sb, "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
