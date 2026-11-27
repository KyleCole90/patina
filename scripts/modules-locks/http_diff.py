#!/usr/bin/env python3
"""Gate 1 for module-gated assignment locks: assignments#show HTML ENV + progression rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON PSQL_CMD
Each request runs on Rails, then progressions are snapshotted and deleted, then Rust."""
import json, re, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path = sys.argv[1:4]
psql = sys.argv[4].split()
s = json.load(open(setup_path))
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
VOLATILE = {"current_user_roles", "csp", "DEEP_LINKING_POST_MESSAGE_ORIGIN", "INCOMPLETE_REGISTRATION",
            "SETTINGS", "page_view_update_url", "ping_url", "RAILS_ENVIRONMENT"}

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect())

def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, dict(r.headers), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode("utf-8", "replace")

def sql(q):
    return subprocess.run(psql + ["-At", "-c", q], capture_output=True, text=True, check=True).stdout

PROG_Q = ("SELECT context_module_id, user_id, workflow_state, current_position, requirements_met, "
          "incomplete_requirements, completed_at, current FROM context_module_progressions ORDER BY 1, 2")

def env_of(body):
    m = ENV_RE.search(body)
    if not m:
        return None
    e = json.loads(m.group(1))
    return {k: v for k, v in e.items() if k not in VOLATILE}

def lock_bits(body):
    return sorted(set(re.findall(r'(?:locked|lock_info|context_module)[^<>]{0,80}', body)))[:40]

cases = [("student", "a1"), ("student", "a2"), ("student", "a3"), ("student", "a4"),
         ("observer", "a3"), ("teacher", "a3"), ("outsider", "a3")]
same = 0
for who, a in cases:
    path = f"/courses/{s['course']}/assignments/{s[a]}"
    sql("DELETE FROM context_module_progressions")
    r = fetch(rails, path, who)
    prog_r = sql(PROG_Q)
    sql("DELETE FROM context_module_progressions")
    u = fetch(rust, path, who)
    prog_u = sql(PROG_Q)
    served = u[1].get("x-canvas-served-by") or u[1].get("X-Canvas-Served-By")
    diffs = []
    if r[0] != u[0]:
        diffs.append(f"status rails={r[0]} rust={u[0]}")
    if r[1].get("Location") != u[1].get("Location"):
        diffs.append(f"location {r[1].get('Location')} vs {u[1].get('Location')}")
    er, eu = env_of(r[2]), env_of(u[2])
    if er != eu:
        keys = sorted(set((er or {}).keys()) | set((eu or {}).keys()))
        for k in keys:
            if (er or {}).get(k) != (eu or {}).get(k):
                diffs.append(f"ENV.{k}: rails={json.dumps((er or {}).get(k))[:300]} rust={json.dumps((eu or {}).get(k))[:300]}")
    if prog_r != prog_u:
        diffs.append(f"progressions rails={prog_r!r} rust={prog_u!r}")
    ok = not diffs
    same += ok
    print(f"{'SAME' if ok else 'DIFF'} {who} {a} status={r[0]}/{u[0]} prog_rows={len(prog_r.splitlines())} served={served}")
    for d in diffs:
        print("   ", d)
print(f"{same}/{len(cases)} identical")
