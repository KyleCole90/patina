#!/usr/bin/env python3
"""Discussion summaries without Bedrock credentials (w16 media-tail). Twins: Rails acts on a,
Rust on b. Compares status and JSON, the ErrorReport row capture_exception writes (request id,
hostname and pid masked), the rate-limit Redis key (value and TTL) and the summaries written.
Then sets the twins' counts to the limit and compares the 429."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", q],
                          capture_output=True, text=True, check=True).stdout.strip()


def redis(*args):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", "5", *args], capture_output=True, text=True, check=True).stdout.strip()


def key(side):
    return f"inst_llm_helper/rate_limit/{s['teacher_uuid_' + side]}/raw-V4_A/20261125"


def post(base, side, who="teacher"):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[f"{who}_{side}_p"]), "Content-Type": "application/json"}
    n = int(psql("select coalesce(max(id),0) from error_reports"))
    url = f"{base}/api/v1/courses/{s['course_' + side]}/discussion_topics/{s['topic_' + side]}/summaries"
    req = urllib.request.Request(url, method="POST", headers=h, data=b"{}")
    try:
        r = urllib.request.urlopen(req, timeout=60); st, body = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        st, body = e.code, e.read().decode()
    row = psql(f"select category, message, user_id, account_id, email, url, subject, user_agent, request_method, request_context_id, created_at, data from error_reports where id > {n} order by id")
    row = re.sub(r"(request_id: ).*", r"\1<rci>", row)
    row = re.sub(r"(hostname: ).*", r"\1<host>", row)
    row = re.sub(r"(pid: ).*", r"\1<pid>", row)
    summaries = psql(f"select count(*) from discussion_topic_summaries where discussion_topic_id = {s['topic_' + side]}")
    ttl = redis("ttl", key(side))
    ttl = "about a day" if ttl.lstrip("-").isdigit() and int(ttl) > 86000 else ttl
    return st, body, row, redis("get", key(side)), ttl, summaries


ok, n = 0, 0
cases = [("teacher summary", "teacher", None), ("student refused", "student", None), ("teacher at the limit", "teacher", "25")]
for label, who, preset in cases:
    for side in "ab":
        if preset:
            redis("set", key(side), preset)
    a, b = post(rails, "a", who), post(rust, "b", who)
    n += 1
    if a == b:
        ok += 1; print(f"PASS {label}: {a[0]} {a[1][:120]} | report: {a[2][:80]!r} | redis {a[3]} ttl {a[4]}")
    else:
        print(f"FAIL {label}:\n  rails={a}\n  rust ={b}")
for side in "ab":
    redis("del", key(side))
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
