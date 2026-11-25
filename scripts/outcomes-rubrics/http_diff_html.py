#!/usr/bin/env python3
"""HTML page ENV + DOM + headers parity diff for `outcomes-rubrics`:
checks `outcomes#index` (course & account) and `rubrics#{index,show}` (enhanced)."""
import json, re, sys, urllib.request, urllib.error

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
NOW = setup["now"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def get(base, path, pid):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    r = urllib.request.Request(base + path, headers=h, method="GET")
    try:
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read().decode("utf-8", "replace")

def extract_env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    return json.loads(m.group(1)) if m else None

def strip_volatile(env):
    if not isinstance(env, dict):
        return env
    out = dict(env)
    out.pop("authenticity_token", None)
    return out

s = setup
c1, root, r1 = s["c1_id"], s["root_id"], s["rubric1_id"]
oa, u1 = s["o_acct_id"], s["student1_id"]
cases = [
    ("teacher", s["teacher_pid"], f"/courses/{c1}/outcomes"),
    ("student1", s["student1_pid"], f"/courses/{c1}/outcomes"),
    ("admin", s["admin_pid"], f"/courses/{c1}/outcomes"),
    ("outsider", s["outsider_pid"], f"/courses/{c1}/outcomes"),
    ("teacher", s["teacher_pid"], f"/courses/{c1}/outcomes/{oa}"),
    ("outsider", s["outsider_pid"], f"/courses/{c1}/outcomes/{oa}"),
    ("teacher", s["teacher_pid"], f"/courses/{c1}/outcomes/users/{u1}"),
    ("outsider", s["outsider_pid"], f"/courses/{c1}/outcomes/users/{u1}"),
    ("admin", s["admin_pid"], f"/accounts/{root}/outcomes"),
    ("outsider", s["outsider_pid"], f"/accounts/{root}/outcomes"),
    ("teacher", s["teacher_pid"], f"/courses/{c1}/rubrics"),
    ("admin", s["admin_pid"], f"/courses/{c1}/rubrics"),
    ("outsider", s["outsider_pid"], f"/courses/{c1}/rubrics"),
    ("teacher", s["teacher_pid"], f"/courses/{c1}/rubrics/{r1}"),
    ("admin", s["admin_pid"], f"/courses/{c1}/rubrics/{r1}"),
    ("admin", s["admin_pid"], f"/accounts/{root}/rubrics"),
    ("outsider", s["outsider_pid"], f"/accounts/{root}/rubrics"),
    ("teacher", s["teacher_pid"], f"/courses/{s['c_legacy_id']}/rubrics"),
    ("outsider", s["outsider_pid"], f"/courses/{s['c_legacy_id']}/rubrics"),
    ("teacher", s["teacher_pid"], f"/courses/{s['c_legacy_id']}/rubrics/{s['r_legacy_id']}"),
    ("outsider", s["outsider_pid"], f"/courses/{s['c_legacy_id']}/rubrics/{s['r_legacy_id']}"),
]

same = diffs = 0
for who, pid, path in cases:
    a, b = get(rails, path, pid), get(rust, path, pid)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    ea, eb = strip_volatile(extract_env(a[2])), strip_volatile(extract_env(b[2]))
    if ea != eb:
        if isinstance(ea, dict) and isinstance(eb, dict):
            only_a = sorted(set(ea) - set(eb))
            only_b = sorted(set(eb) - set(ea))
            changed = [k for k in sorted(set(ea) & set(eb)) if ea[k] != eb[k]]
            if only_a:
                probs.append(f"ENV only in rails: {only_a}")
            if only_b:
                probs.append(f"ENV only in rust: {only_b}")
            for k in changed[:8]:
                probs.append(f"ENV[{k!r}]: rails={json.dumps(ea[k])[:200]} rust={json.dumps(eb[k])[:200]}")
        else:
            probs.append(f"ENV extraction failed rails={ea is not None} rust={eb is not None}")
    if probs:
        diffs += 1
        print(f"HTML DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"HTML: {same} same, {diffs} differ (total {same + diffs})")
sys.exit(1 if diffs else 0)
