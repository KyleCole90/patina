"""After `module-progression/common.sh mp2`: compare the version YAML each
quiz request wrote on Rails and on Rust, byte for byte except ids, times,
tokens, uuids, anonymous ids and the clock in bodies (key order and Ruby tags must match).
The setup makes one quiz per side (Rails' first), so the newest two quizzes
pick each side's rows. Usage: SLOT=6 quiz_yaml_diff.py"""
import os, re, subprocess, sys

db = f"canvas_test_{os.environ.get('SLOT', '6')}"

def psql(sql):
    return subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", db,
                           "-At", "-F", "\x1f", "-R", "\x1e"], input=sql, capture_output=True, text=True, check=True).stdout

def norm(y):
    # random per row on each side
    y = re.sub(r"(?m)^anonymous_id: \w+$", "anonymous_id: A", y)
    y = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", y)
    y = re.sub(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( Z| UTC)?", "T", y)
    y = re.sub(r"'?\b[0-9a-f]{40,}\b'?", "TOK", y)
    y = re.sub(r"-?\b\d{3,}\b", "N", y)
    return y

ok = bad = 0
rails_q, rust_q = sorted(int(x) for x in psql(
    "SELECT id FROM quizzes ORDER BY id DESC LIMIT 2").split("\x1e") if x.strip())
def side(vtype, pat):
    return [r.split("\x1f") for r in psql(
        f"SELECT v.id, v.yaml FROM versions v WHERE v.versionable_type = '{vtype}' AND v.yaml LIKE '%{pat}%' "
        "ORDER BY v.versionable_id, v.number").split("\x1e") if r.strip()]
for vtype, pat in (("Submission", "quiz: {q}, score"), ("Quizzes::QuizSubmission", "\nquiz_id: {q}\n")):
    a_rows, b_rows = side(vtype, pat.format(q=rails_q)), side(vtype, pat.format(q=rust_q))
    if len(a_rows) != len(b_rows):
        bad += 1
        print(f"DIFF {vtype}: {len(a_rows)} rows on Rails, {len(b_rows)} on Rust")
    for a, b in zip(a_rows, b_rows):
        same = norm(a[1]) == norm(b[1])
        ok += same
        bad += not same
        print(f"{'SAME' if same else 'DIFF'} {vtype} versions {a[0]} (rails) vs {b[0]} (rust)")
        if not same:
            import difflib
            for line in list(difflib.unified_diff(norm(a[1]).splitlines(), norm(b[1]).splitlines(), lineterm="", n=1))[2:30]:
                print("   ", line)
print(f"{ok} of {ok + bad} identical")
sys.exit(1 if bad else 0)
