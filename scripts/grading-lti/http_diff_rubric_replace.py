#!/usr/bin/env python3
"""Gate 1: POST /courses/:id/rubric_associations replacing a grading association
(RubricAssociation#assert_uniqueness), with the resulting DB rows."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d",
                           f"canvas_test_{s.get('slot', 13)}", "-Atc", sql], capture_output=True, text=True).stdout.strip()


def send(base, who, t):
    tw = s["twins"][t]
    form = [("rubric_association[rubric_id]", tw["new"]), ("rubric_association[association_type]", "Assignment"),
            ("rubric_association[association_id]", tw["a"]), ("rubric_association[purpose]", "grading"),
            ("rubric_association[use_for_grading]", "1")]
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/courses/{s['course_id']}/rubric_associations", data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def state(t):
    tw = s["twins"][t]
    return (q(f"select count(*) from rubric_associations where id={tw['old_assoc']}"),
            q(f"select association_count, read_only from rubrics where id={tw['old']}"),
            q(f"select rubric_association_id is null from assessment_requests where id={tw['req']}"),
            q(f"select count(*) from rubric_associations where association_id={tw['a']} and association_type='Assignment' and purpose='grading'"))


def norm(b, t):
    tw = s["twins"][t]
    for k, v in tw.items():
        b = re.sub(rf"\b{v}\b", f"<{k}>", b)
    b = re.sub(rf"\b{tw['new']}_\d+", "<cid>", b)
    b = b.replace(f"RR New {t}", "RR New T").replace(f"RR A {t}", "RR A T")
    try:
        j = json.loads(re.sub(r':<(\w+)>', r':"<\1>"', b))
    except ValueError:
        return b

    def walk(x):
        if isinstance(x, dict):
            return {k: ("V" if k in ("created_at", "updated_at", "id", "user_id", "asset_id", "assessor_asset_id",
                                     "assessor_id", "uuid", "rubric_association_id") and v is not None else walk(v)) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(i) for i in x]
        return x
    return walk(j)


same, total = 0, 0
for who in ("student", "teacher"):
    a, b = send(rails, who, "r"), send(rust, who, "u")
    total += 2
    ra, rb = (a[0], norm(a[1], "r")), (b[0], norm(b[1], "u"))
    if ra != rb:
        print(f"DIFF {who} response")

        def d(x, y, path=""):
            if isinstance(x, dict) and isinstance(y, dict):
                for k in sorted(set(x) | set(y)):
                    if x.get(k) != y.get(k):
                        d(x.get(k), y.get(k), f"{path}.{k}")
            elif isinstance(x, (list, tuple)) and isinstance(y, (list, tuple)) and len(x) == len(y):
                for i, (u, v) in enumerate(zip(x, y)):
                    d(u, v, f"{path}[{i}]")
            else:
                print(f"  {path}: rails={json.dumps(x)[:300]} rust={json.dumps(y)[:300]}")
        d(ra, rb)
    else:
        same += 1
    sa, sb = state("r"), state("u")
    if sa != sb:
        print(f"DIFF {who} db\n  rails {sa}\n  rust  {sb}")
    else:
        same += 1
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
