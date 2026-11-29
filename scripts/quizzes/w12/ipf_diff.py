#!/usr/bin/env python3
"""Gate 1: take POST on IP-filtered quizzes (request.remote_ip against quiz.ip_filter)."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "ipf_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, data=b"", method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    loc = re.sub(r"\d{3,}", "N", r.headers.get("Location") or "")
    return r.status, loc + "\n" + r.read().decode(errors="replace")


def norm(body):
    m = re.search(r'<div id="content".*?(?=<div id="right-side|$)', body, re.S)
    s = m.group(0) if m else body[:2000]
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
    s = re.sub(r"\b(IP \w+|IPS|W12 IP) [RS]\b", r"\1 X", s)
    s = re.sub(r"\d{3,}", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n").replace(", \"", ",\n\"").split("\n")


ok = 0
ks = list(seed["rails"]["quizzes"])
for k in ks:
    rs, us = seed["rails"], seed["rust"]
    a = get(RAILS, f"/courses/{rs['course']}/quizzes/{rs['quizzes'][k]}/take", rs["student"])
    b = get(RUST, f"/courses/{us['course']}/quizzes/{us['quizzes'][k]}/take", us["student"])
    af, bf = norm(a[1]), norm(b[1])
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", k, a[0])
    else:
        print("DIFF", k, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=1))[:60]:
            print("   ", line[:250])
print(f"\n{ok}/{len(ks)} identical")
sys.exit(0 if ok == len(ks) else 1)
