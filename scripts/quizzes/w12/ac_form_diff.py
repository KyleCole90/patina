#!/usr/bin/env python3
"""Gate 1: the take page's access code form (access_code.html.erb under quizzes#show)."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "access_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    data = None
    if path.startswith("POST "):
        path = path[5:]
        data = b"access_code=wrong"
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    cookie = any(c.startswith("_normandy_session=") for c in (r.headers.get_all("Set-Cookie") or []))
    return r.status, r.read().decode(errors="replace") + ("\nPOSTED" if data else "") + f"\nSETS_SESSION {cookie}"


def n(x):
    x = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="TOKEN"', x)
    x = re.sub(r"\b(R|S)\b", "X", x)
    x = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "T", x)
    return re.sub(r"\d+", "N", x)


def facts(body):
    out = []
    m = re.search(r'<div id="content".*?(?=<div id="right-side|<footer|$)', body, re.S)
    c = m.group(0) if m else "NO CONTENT"
    c = re.sub(r"\s+", " ", c)
    c = re.sub(r"\s*<", "<", c)
    out += [l for l in re.sub(r">\s*", ">", c).replace(">", ">\n").split("\n")]
    out.append("TITLE " + (re.search(r"<title>(.*?)</title>", body, re.S) or [None, "?"])[1].strip())
    out += ["CRUMB " + x for x in re.findall(r'<a href="[^"]*"[^>]*><span class="ellipsible">([^<]*)</span>', body)]
    out += ["BUNDLE " + x for x in sorted(set(re.findall(r'"(quiz_show|quizzes_access_code|quiz_submission|submission_download)"', body)))]
    m = re.search(r"ENV = (\{.*?\});\n", body)
    env = json.loads(m.group(1)) if m else {}
    for k in sorted(env):
        if k in ("csrf_token", "current_user_roles", "SETTINGS", "DOMAIN_ROOT_ACCOUNT_UUID", "page_view_update_url",
                 "current_user_usage_metrics_id", "current_user_uuid", "user_cache_key"):
            continue
        v = env[k]
        if k == "current_user" and isinstance(v, dict):
            v = {x: y for x, y in v.items() if x != "anonymous_id"}
        out.append(f"ENV {k} = " + json.dumps(v, sort_keys=True)[:300])
    # every Rails page rewrites the session for a test login; only the POST's stored code counts
    if "\nPOSTED\n" in body[-60:]:
        out.append(body.rsplit("\n", 1)[-1])
    return [n(x) for x in out]


def cases(s):
    return [
        ("take without code", f"/courses/{s['course']}/quizzes/{s['quiz']}/take"),
        ("take with query", f"/courses/{s['course']}/quizzes/{s['quiz']}/take?foo=1"),
        ("POST take wrong code", f"POST /courses/{s['course']}/quizzes/{s['quiz']}/take?user_id={s['user']}"),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (name, rp), (_, sp) in zip(rc, sc):
    a, b = get(RAILS, rp, seed["rails"]["student"]), get(RUST, sp, seed["rust"]["student"])
    af, bf = facts(a[1]), facts(b[1])
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", name, a[0], len(af), "facts")
    else:
        print("DIFF", name, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=1))[:60]:
            print("   ", line[:250])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
