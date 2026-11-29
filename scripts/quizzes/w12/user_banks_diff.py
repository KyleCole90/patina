#!/usr/bin/env python3
"""Gate 1: a user's bookmarked question banks page."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "user_banks_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode(errors="replace")
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-ub-{base[-6:-5]}-{path.split('/')[2]}.html", "w").write(body)
    return r.status, body


def norm(body):
    m = re.search(r'<div id="main".*?</div>\s*</div>\s*</div>\s*(?=<div)|<div id="main".*', body, re.S)
    s = m.group(0) if m else body[:2000]
    t = re.search(r"<title>.*?</title>", body, re.S)
    s = (t.group(0) if t else "") + s
    e = re.search(r"ENV = (\{.*?\});\n", body)
    if e:
        env = json.loads(e.group(1))
        cu = env.get("current_user") or {}
        for k in ("anonymous_id",):
            cu.pop(k, None)
        for k in ("current_user_usage_metrics_id", "current_user_uuid", "user_cache_key"):
            env.pop(k, None)
        s += "\nENV " + json.dumps(env, sort_keys=True, indent=0)
    s = re.sub(r"verifier=[^&\"]+", "verifier=V", s)
    s = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", s)
    s = re.sub(r"\b(UB \w+|UBT|UBN|W12 UB) [RS]\b", r"\1 X", s)
    s = re.sub(r"\d{3,}", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n").replace(", \"", ",\n\"").split("\n")


ok = 0
cases = [("bookmarks", "/users/{user}/question_banks", "teacher"), ("no bookmarks", "/users/{empty_user}/question_banks", "empty")]
for name, tpl, who in cases:
    rs, us = seed["rails"], seed["rust"]
    a = get(RAILS, tpl.format(**rs), rs[who])
    b = get(RUST, tpl.format(**us), us[who])
    af, bf = norm(a[1]), norm(b[1])
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", name, a[0])
    else:
        print("DIFF", name, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=1))[:60]:
            print("   ", line[:250])
print(f"\n{ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
