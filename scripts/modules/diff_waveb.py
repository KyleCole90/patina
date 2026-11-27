#!/usr/bin/env python3
"""Compare Rails vs Rust Gate 1 JSON outputs for Targets 3, 6, 7, scrubbing auto-increment IDs."""
import json, sys

def norm_t3(lst):
    out = {}
    for k, resp, snap in lst:
        st, body = resp
        out[k] = {
            "status": st,
            "body": body,
            "overrides": [(o["set_type"], o["title"], o["ws"]) for o in snap["overrides"]],
            "ov_students": [o["ws"] for o in snap["ov_students"]],
            "submissions": sorted((str(sub["ws"]), str(sub["due"]), str(sub["gp"])) for sub in snap["submissions"]),
            "scores": sorted((str(sc["cs"]), str(sc["fs"]), str(sc["ws"])) for sc in snap["scores"]),
        }
    return out

def scrub_ids(v):
    if isinstance(v, dict):
        return {
            k: scrub_ids(val)
            for k, val in v.items()
            if k not in ("id", "course_id", "root_account_id", "trigger_assignment_id",
                         "assignment_id", "submission_id", "module_id", "context_id",
                         "context_module_id", "content_id", "created_at", "updated_at")
        }
    if isinstance(v, list):
        return [scrub_ids(x) for x in v]
    return v

def compare(name, f1, f2, fn):
    a = fn(json.load(open(f1)))
    b = fn(json.load(open(f2)))
    keys = sorted(set(a) | set(b))
    ok = 0
    for k in keys:
        if a.get(k) == b.get(k):
            ok += 1
        else:
            print(f"[{name}] DIFF on {k}:")
            print("  RAILS:", json.dumps(a.get(k), sort_keys=True)[:400])
            print("  RUST :", json.dumps(b.get(k), sort_keys=True)[:400])
    print(f"[{name}] {ok}/{len(keys)} exact match")

for arg in sys.argv[1:]:
    if arg == "t3":
        compare("T3", "/tmp/w11-m/t3_rails.json", "/tmp/w11-m/t3_rust.json", norm_t3)
    elif arg == "t6":
        compare("T6", "/tmp/w11-m/t6_rails.json", "/tmp/w11-m/t6_rust.json", scrub_ids)
    elif arg == "t7":
        compare("T7", "/tmp/w11-m/t7_rails.json", "/tmp/w11-m/t7_rust.json", scrub_ids)
