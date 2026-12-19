#!/usr/bin/env python3
"""Concurrent first visits to a discussion topic page (w32 small-tails item 4).

    participant_race.py SEED.json RAILS_BASE RUST_BASE [ROUNDS]

For each student, CONCURRENCY GETs of /courses/:c/discussion_topics/:t start
at once as that student (X-Canvas-Test-Pseudonym), so several requests try
to create the same discussion_topic_participants row. Rails absorbs the
unique violation with DiscussionTopic.unique_constraint_retry. Per server it
reports the status counts and the participant rows (one per student, with
the same workflow_state, unread_entry_count and subscribed).
Env: SLOT (11), CONCURRENCY (8).
"""
import collections, json, os, subprocess, sys, threading, urllib.error, urllib.request

seed = json.load(open(sys.argv[1]))
bases = {"rails": sys.argv[2], "rust": sys.argv[3]}
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 1
SLOT = os.environ.get("SLOT", "11")
CONC = int(os.environ.get("CONCURRENCY", "8"))
DB = f"canvas_test_{SLOT}"

def psql(q):
    return subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-AtF|", "-c", q],
                          capture_output=True, text=True).stdout.split("\n")

def get(base, pseudonym, out):
    req = urllib.request.Request(f"{base}/courses/{seed['course']}/discussion_topics/{seed['topic']}",
                                 headers={"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(pseudonym)})
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            out.append(r.status); r.read()
    except urllib.error.HTTPError as e:
        out.append(e.code)
    except Exception as e:  # noqa: BLE001
        out.append(type(e).__name__)

users = ",".join(str(u) for u, _ in seed["students"])
result = {}
for name, base in bases.items():
    statuses = []
    for _ in range(rounds):
        psql(f"DELETE FROM discussion_topic_participants WHERE discussion_topic_id={seed['topic']} AND user_id IN ({users})")
        for _uid, pid in seed["students"]:
            barrier = threading.Barrier(CONC)
            def one():
                barrier.wait(); get(base, pid, statuses)
            ts = [threading.Thread(target=one) for _ in range(CONC)]
            [t.start() for t in ts]; [t.join() for t in ts]
    rows = [r for r in psql(f"SELECT user_id, workflow_state, unread_entry_count, subscribed FROM discussion_topic_participants "
                            f"WHERE discussion_topic_id={seed['topic']} AND user_id IN ({users}) ORDER BY user_id") if r]
    per_user = collections.Counter(r.split("|")[0] for r in rows)
    result[name] = {"statuses": dict(collections.Counter(map(str, statuses))), "rows": len(rows),
                    "dupes": sum(1 for c in per_user.values() if c > 1),
                    "shape": sorted(collections.Counter("|".join(r.split("|")[1:]) for r in rows).items())}
    print(name, json.dumps(result[name]))
diffs = [k for k in ("statuses", "rows", "dupes", "shape") if result["rails"][k] != result["rust"][k]]
print("TOTAL DIFFS race:", len(diffs), diffs)
