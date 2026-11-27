#!/usr/bin/env python3
"""Gate 1 HTTP parity for gradebooks#grade_summary anonymous comment author."""
import json, re, sys, urllib.request, urllib.error

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def fetch(pid, base, path):
    req = urllib.request.Request(
        base + path,
        headers={
            "Host": "www.example.com",
            "Accept": "text/html",
            "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Pseudonym": str(pid),
            "X-Canvas-Test-Now": "2026-11-27T12:00:00Z",
            "X-Canvas-Test-Time-Frozen": "1",
        },
    )
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def extract_submissions_env(html):
    marker = "ENV = "
    idx = html.find(marker)
    if idx < 0:
        return None
    env, _ = json.JSONDecoder().raw_decode(html[idx + len(marker):])
    subs = env.get("submissions") or []
    return sorted(subs, key=lambda x: str(x.get("assignment_id", "")))

def extract_comment_authors(html):
    # Extract comment rows (body, author+date) from comments_thread_* rows
    rows = []
    for block in re.findall(r'<tr id="comments_thread_(\d+)"[^>]*>(.*?)</tr>\s*<tr id="rubric_', html, re.S):
        aid, inner = block
        pairs = re.findall(r'<span style="white-space: pre-wrap;">(.*?)</span>.*?</td>\s*<td>\s*(.*?)\s*</td>', inner, re.S)
        rows.append((aid, [(re.sub(r'\s+', ' ', b).strip(), re.sub(r'\s+', ' ', a).strip()) for b, a in pairs]))
    return sorted(rows)

c = S["course"]
s1 = S["s1"]["id"]

cases = [
    ("student views own grade summary with anon peer comments", S["s1"]["p"], f"/courses/{c}/grades"),
    ("teacher views student grade summary", S["teacher"]["p"], f"/courses/{c}/grades/{s1}"),
    ("other student refused viewing s1 grade summary", S["s2"]["p"], f"/courses/{c}/grades/{s1}"),
]

passed = 0
for name, pid, path in cases:
    sr, br = fetch(pid, RAILS, path)
    su, bu = fetch(pid, RUST, path)
    if sr != su:
        print(f"  FAIL  {name}: status rails={sr} rust={su}")
        continue
    er, eu = extract_submissions_env(br), extract_submissions_env(bu)
    tr, tu = extract_comment_authors(br), extract_comment_authors(bu)
    if er == eu and tr == tu:
        passed += 1
        print(f"  PASS  {name} (comments={tr})")
    else:
        print(f"  FAIL  {name}:")
        if er != eu:
            print(f"    ENV submissions diff:\n      R: {json.dumps(er)[:300]}\n      U: {json.dumps(eu)[:300]}")
        if tr != tu:
            print(f"    HTML comment tables diff:\n      R: {tr}\n      U: {tu}")

print(f"{passed} of {len(cases)} identical")
sys.exit(0 if passed == len(cases) else 1)
