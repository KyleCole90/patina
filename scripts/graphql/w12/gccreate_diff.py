#!/usr/bin/env python3
"""Gate 1 HTTP parity for the CreateDiscussionTopic group discussions (twin fixtures)."""
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
HERE = os.path.dirname(os.path.abspath(__file__))
DOCS = {"CreateDiscussionTopic": open(os.path.join(HERE, "gcreate_doc.graphql")).read()}


def gql_post(base_url, pid, op, variables):
    body = json.dumps({"operationName": op, "query": DOCS[op], "variables": variables}).encode()
    req = urllib.request.Request(
        f"{base_url}/api/graphql", data=body, method="POST",
        headers={
            "Host": "www.example.com", "Content-Type": "application/json",
            "Accept": "application/json", "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode())


def normalize(obj, env):
    id_map = {str(v): f"<{k}>" for k, v in env.items() if isinstance(v, int)}

    def walk(x):
        if isinstance(x, dict):
            return {k: walk(v) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(v) for v in x]
        if isinstance(x, str):
            try:
                dec = base64.b64decode(x, validate=True).decode()
                if re.fullmatch(r"[A-Za-z]+-\d+", dec):
                    t, i = dec.split("-")
                    return f"{t}:" + walk(i)
            except Exception:
                pass
            if x in id_map:
                return id_map[x]
            if x.isdigit():
                return "<new>"
            if re.fullmatch(r"(teacher|s1|s2|GC) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2|GC) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


CT = "CreateDiscussionTopic"
s = str


def v(e, title, published=True, **asg):
    a = {"postToSis": False, "gradingType": "points", "importantDates": False, "assignmentGroupId": s(e["g1_id"]),
         "peerReviews": None, "onlyVisibleToOverrides": False, "gradingStandardId": None, "forCheckpoints": False,
         "suppressAssignment": False, "assetProcessors": [], "pointsPossible": 10, "dueAt": None, "lockAt": None,
         "unlockAt": None, "assignmentOverrides": None, "courseId": s(e["course_id"]), "name": title}
    a.update(asg)
    return {"contextId": s(e["course_id"]), "contextType": "Course", "title": title, "message": f"<p>{title} body</p>",
            "published": published, "discussionType": "threaded", "requireInitialPost": False, "delayedPostAt": None,
            "lockAt": None, "allowRating": False, "onlyGradersCanRate": False, "todoDate": None, "podcastEnabled": False,
            "podcastHasStudentPosts": False, "locked": False, "expanded": False, "expandedLocked": False,
            "sortOrder": "desc", "sortOrderLocked": False, "isAnonymousAuthor": False, "anonymousState": None,
            "specificSections": "all", "groupCategoryId": None, "checkpoints": [], "assignment": a}


FUTURE = "2027-03-01T12:00:00Z"
PAST = "2025-01-01T12:00:00Z"


def plain(e, title, **top):
    out = v(e, title)
    out["assignment"] = None
    out.update(top)
    return out


def ckg(e, title):
    out = v(e, title)
    out["groupCategoryId"] = s(e["gc_id"])
    a = out["assignment"]
    for k in ["pointsPossible", "dueAt", "lockAt", "unlockAt", "assignmentOverrides"]:
        a.pop(k, None)
    a["forCheckpoints"] = True
    out["checkpoints"] = [
        {"checkpointLabel": "reply_to_topic", "pointsPossible": 5, "dates": [{"type": "everyone", "dueAt": FUTURE, "unlockAt": None, "lockAt": None}], "repliesRequired": 2},
        {"checkpointLabel": "reply_to_entry", "pointsPossible": 4, "dates": [{"type": "everyone", "dueAt": FUTURE, "unlockAt": None, "lockAt": None}], "repliesRequired": 2},
    ]
    return out


cases = [
    ("GD:graded_group", "teacher_pid", CT, lambda e: {**v(e, "D4"), "groupCategoryId": s(e["gc_id"])}),
    ("GD:graded_checkpointed_group", "teacher_pid", CT, lambda e: ckg(e, "D5")),
    ("GD:file_group", "teacher_pid", CT, lambda e: plain(e, "D6", groupCategoryId=s(e["gc_id"]), fileId=s(e["att_id"]))),
    ("GD:group_topic", "teacher_pid", CT, lambda e: plain(e, "D1", groupCategoryId=s(e["gc_id"]))),
    ("GD:group_unpublished", "teacher_pid", CT, lambda e: plain(e, "D2", groupCategoryId=s(e["gc_id"]), published=False)),
    ("GD:group_post_delayed", "teacher_pid", CT, lambda e: plain(e, "D3", groupCategoryId=s(e["gc_id"]), delayedPostAt=FUTURE)),
]

ok = bad = 0
for label, who, op, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], op, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], op, vfn(u_env))
    rn, un = normalize(rb, r_env), normalize(ub, u_env)
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rn, sort_keys=True))
        print("  RUST :", json.dumps(un, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs}) {json.dumps(rn)[:160]}")
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
