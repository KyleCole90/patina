#!/usr/bin/env python3
"""Gate 1: eula_launch (LTI 1.3 login form, cached id_token claims, hint JWT)."""
import base64, json, re, subprocess, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def redis(*a):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", "14", *a],
                          capture_output=True, text=True).stdout


def keys():
    return set(redis("--scan", "--pattern", "*:external_tool:id_token:*").split())


def b64(seg):
    return json.loads(base64.urlsafe_b64decode(seg + "=" * (-len(seg) % 4)))


def get(base, who, tool, ctx="courses"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    before = keys()
    try:
        r = urllib.request.urlopen(urllib.request.Request(
            f"{base}/{ctx}/{s['course_id'] if ctx == 'courses' else s['root_id']}/external_tools/{s[tool]}/eula_launch",
            headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    new = sorted(keys() - before)
    uid = s[who + "_id"]
    lti_id, ctx_id = (q(f"select coalesce(lti_id,'-')||'|'||coalesce(lti_context_id,'-') from users where id={uid}").split("|") + ["", ""])[:2]
    def sub(t):
        for v, k in ((lti_id, "<LTI_ID>"), (ctx_id, "<CTX_ID>")):
            if v and v != "-":
                t = t.replace(v, k)
        return re.sub(r"EU ([a-z])[12]\b", r"EU \1N", t)
    payload = hint = None
    if new:
        raw = redis("GET", new[0]).strip()
        ttl = int(redis("TTL", new[0]).strip())
        p = json.loads(sub(raw).replace(f'"{uid}"', '"<UID>"'))
        pp = p["post_payload"]
        for k in ("nonce", "iat", "exp"):
            pp[k] = "<%s>" % k if k in pp else None
        payload = (len(new), ttl > 280, json.dumps(p, sort_keys=True))
    m = re.search(r'name="lti_message_hint" id="lti_message_hint" value="([^"]+)"', body)
    if m:
        hdr, claims = b64(m.group(1).split(".")[0]), b64(m.group(1).split(".")[1])
        claims["verifier"] = len(claims.get("verifier", ""))
        claims["exp"] = "<exp>"
        hint = (hdr, claims)
    env = ENV_RE.search(body)
    env = json.loads(env.group(1)) if env else None
    b = ENV_RE.sub("ENV = <E>;", body).replace("&#x2f;", "/")
    b = re.sub(r'name="lti_message_hint" id="lti_message_hint" value="[^"]+"', 'name="lti_message_hint" value="H"', b)
    b = re.sub(r'data-tool-wrapper-id="[^"]+"', 'data-tool-wrapper-id="U"', b)
    b = re.sub(r'(name="csrf-token" content=|name="authenticity_token" value=)"[^"]+"', r'\1"CSRF"', b)
    b = re.sub(r"<!--.*?-->", "", b, flags=re.S)
    b = re.sub(r"\s+>", ">", re.sub(r"\s+", " ", re.sub(r">\s+", ">", re.sub(r"\s+<", "<", sub(b))))).strip()
    if env:
        for k in ("current_user_id", "current_user_global_id", "current_user", "current_user_uuid",
                  "current_user_usage_metrics_id", "user_cache_key"):
            env.pop(k, None)
    saved = q(f"select lti_context_id is not null from users where id={uid}")
    return r.status, payload, hint, b, json.dumps(env, sort_keys=True), saved


cases = [("student", "s", "plain"), ("teacher", "t", "plain"), ("custom", "s", "custom"), ("v11", "s", "tool11"),
         ("outsider", "o", "plain"), ("account", "s", "acct", "accounts"), ("account_outsider", "o", "acct", "accounts"),
         ("student_view", "v", "plain")]
same = 0
for name, who, tool, *ctx in cases:
    a, b = get(rails, who + "1", tool, *ctx), get(rust, who + "2", tool, *ctx)
    if a == b:
        same += 1
        continue
    labels = ["status", "redis", "hint", "html", "env", "saved"]
    for lab, x, y in zip(labels, a, b):
        if x != y:
            x, y = str(x), str(y)
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            print(f"DIFF {name} {lab}\n  rails {x[max(0, i - 200):i + 300]}\n  rust  {y[max(0, i - 200):i + 300]}")
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
