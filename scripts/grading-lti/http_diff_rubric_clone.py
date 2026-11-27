#!/usr/bin/env python3
"""Gate 1 for PUT /courses/:id/rubrics/:id on a read-only (shared) rubric:
no clone when criteria are unchanged, clone when they change."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
c = s["course_id"]


def send(base, path, who, data):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "Content-Type": "application/x-www-form-urlencoded"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(data).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def params(t, title, full_pts):
    tw = s["twins"][t]
    return [
        ("_method", "PUT"),
        ("rubric_association_id", tw["as1"]),
        ("rubric[title]", title),
        ("rubric[points_possible]", full_pts),
        ("rubric[free_form_criterion_comments]", "0"),
        ("rubric[criteria][0][description]", "Crit"),
        ("rubric[criteria][0][long_description]", ""),
        ("rubric[criteria][0][points]", full_pts),
        ("rubric[criteria][0][id]", tw["crit_id"]),
        ("rubric[criteria][0][criterion_use_range]", "false"),
        ("rubric[criteria][0][ratings][0][description]", "Full"),
        ("rubric[criteria][0][ratings][0][points]", full_pts),
        ("rubric[criteria][0][ratings][0][id]", tw["rating_ids"][0]),
        ("rubric[criteria][0][ratings][1][description]", "None"),
        ("rubric[criteria][0][ratings][1][points]", "0"),
        ("rubric[criteria][0][ratings][1][id]", tw["rating_ids"][1]),
        ("rubric_association[association_type]", "Assignment"),
        ("rubric_association[association_id]", tw["a1"]),
        ("rubric_association[purpose]", "grading"),
        ("rubric_association[use_for_grading]", "1"),
        ("rubric_association[hide_score_total]", "0"),
        ("title", f"RC A1 {t}"),
    ]


def norm(body, t, new_ids):
    tw = s["twins"][t]
    body = body.replace(tw["crit_id"], "<crit>")
    for i, rid in enumerate(tw["rating_ids"]):
        body = body.replace(rid, f"<rating{i}>")
    for k, v in [("rubric_id", tw["rubric_id"]), ("a1", tw["a1"]), ("as1", tw["as1"])] + new_ids:
        body = re.sub(rf":{v}\b", f':"<{k}>"', body)
        body = re.sub(rf"\b{v}\b", f"<{k}>", body)
    body = body.replace(f"RC A1 {t}", "RC A1 T").replace(f"RC Rubric {t}", "RC Rubric T")
    try:
        j = json.loads(body)
    except ValueError:
        return body

    def walk(x):
        if isinstance(x, dict):
            return {k: ("V" if k in ("created_at", "updated_at", "user_id") and v is not None else walk(v)) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(i) for i in x]
        return x
    return walk(j)


cases = [
    ("student_refused", "student", "RC Rubric {t}", "5"),
    ("unchanged_no_clone", "teacher", "RC Rubric {t}", "5"),
    ("changed_points_clone", "teacher", "RC Rubric {t}", "7"),
]
same = 0
for name, who, title, pts in cases:
    out = {}
    for t, base in (("r", rails), ("u", rust)):
        st, body = send(base, f"/courses/{c}/rubrics/{s['twins'][t]['rubric_id']}", who, params(t, title.format(t=t), pts))
        new_ids = []
        try:
            j = json.loads(body)
            rid = j.get("rubric", {}).get("id")
            if rid and rid != s["twins"][t]["rubric_id"]:
                new_ids.append(("new_rubric", rid))
        except (ValueError, AttributeError):
            pass
        out[t] = (st, norm(body, t, new_ids))
    if out["r"] != out["u"]:
        print(f"DIFF {name}\n  rails {json.dumps(out['r'])[:1500]}\n  rust  {json.dumps(out['u'])[:1500]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
