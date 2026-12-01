#!/usr/bin/env python3
"""LLM summary parity for cached summary reuse, Cedar ON, and Bedrock credentials (with optional fake Bedrock)."""
import json, os, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"
MODE = os.environ.get("LLM_MODE", "reuse_and_cedar")


def psql(q):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", q],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def redis(*args):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", "5", *args],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def post(base, side, which, payload=b"{}"):
    h = {
        "Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"]), "Content-Type": "application/json",
    }
    n = int(psql("select coalesce(max(id),0) from error_reports"))
    tid = s[f"{which}_{side}"]
    url = f"{base}/api/v1/courses/{s['course_' + side]}/discussion_topics/{tid}/summaries"
    req = urllib.request.Request(url, method="POST", headers=h, data=payload)
    try:
        r = urllib.request.urlopen(req, timeout=60)
        st, body = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        st, body = e.code, e.read().decode()
    body = re.sub(r'"id":\d+', '"id":<id>', body)
    err = psql(f"select category, message, data from error_reports where id > {n} order by id")
    err = re.sub(r"(request_id: ).*", r"\1<rci>", err)
    err = re.sub(r"(hostname: ).*", r"\1<host>", err)
    err = re.sub(r"(pid: ).*", r"\1<pid>", err)
    sums = psql(f"select llm_config_version, dynamic_content_hash, summary, input_tokens, output_tokens, parent_id is not null, locale, user_input from discussion_topic_summaries where discussion_topic_id = {tid} order by id")
    enabled = psql(f"select summary_enabled from discussion_topics where id = {tid}")
    key = f"inst_llm_helper/rate_limit/{s['teacher_uuid_' + side]}/raw-V4_A/20261125"
    return st, body, err, sums, enabled, redis("get", key)


ok, n = 0, 0
cases = [("cached reuse", "cached", b"{}"), ("fresh topic", "fresh", b"{}")]
if MODE == "bedrock_focus":
    cases = [("fresh with focus", "fresh", json.dumps({"userInput": "key takeaways"}).encode())]
for label, which, payload in cases:
    a, b = post(rails, "a", which, payload), post(rust, "b", which, payload)
    n += 1
    if a == b:
        ok += 1
        print(f"PASS {label}: {a[0]} {a[1][:120]} enabled={a[4]} redis={a[5]}")
    else:
        print(f"FAIL {label}:")
        for k, x, y in zip(("status", "body", "error_report", "summaries", "summary_enabled", "redis"), a, b):
            if x != y:
                print(f"  {k}:\n    rails={x!r}\n    rust ={y!r}")
for side in "ab":
    redis("del", f"inst_llm_helper/rate_limit/{s['teacher_uuid_' + side]}/raw-V4_A/20261125")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
