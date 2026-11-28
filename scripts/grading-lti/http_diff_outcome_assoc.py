#!/usr/bin/env python3
"""Gate 1: outcome / outcome group descriptions with file links
(LinkedAttachmentHandler attachment_associations)."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
c, att = s["course_id"], s["att"]


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def send(base, method, path, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s["teacher_p"])}
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def norm(b, t):
    tw = s["twins"][t]
    b = b.replace(f"OA G {t}", "OA G T").replace(f"OA O {t}", "OA O T").replace(f"new {t}", "new T")
    for k, v in tw.items():
        b = re.sub(rf"\b{v}\b", f"<{k}>", b)
    # ids of the rows this request creates
    b = re.sub(r'(outcome_groups|outcomes)/\d{3,}', r'\1/<new>', b)
    b = re.sub(r'"id":\d{3,}', '"id":<new>', b)
    try:
        j = json.loads(b)
    except ValueError:
        return b

    def walk(x):
        if isinstance(x, dict):
            return {k: ("V" if k in ("id", "created_at", "updated_at") and isinstance(v, (int, str)) and v is not None else walk(v)) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(i) for i in x]
        return x
    return walk(j)


def assoc(t):
    tw = s["twins"][t]
    return q(f"""select string_agg(context_type||'/'||attachment_id||'/'||coalesce(context_concern,'-')||'/'||coalesce(root_account_id::text,'-')||'/'||(user_id is not null)::text, ',' order by context_type)
                 from attachment_associations where attachment_id={att} and
                 ((context_type='LearningOutcomeGroup' and context_id in (select id from learning_outcome_groups where id={tw['group']} or learning_outcome_group_id={tw['group']}))
                  or (context_type='LearningOutcome' and (context_id={tw['outcome']} or context_id in (select content_id from content_tags where associated_asset_id={tw['group']} and content_type='LearningOutcome'))))""")


link = f'<p><a href="/courses/{c}/files/{att}/download">f</a></p>'
cases = [
    ("create_subgroup", "POST", lambda t: f"/api/v1/courses/{c}/outcome_groups/{s['twins'][t]['group']}/subgroups", lambda t: [("title", f"new {t}"), ("description", link)]),
    ("update_group", "PUT", lambda t: f"/api/v1/courses/{c}/outcome_groups/{s['twins'][t]['group']}", lambda t: [("description", link)]),
    ("create_outcome", "POST", lambda t: f"/api/v1/courses/{c}/outcome_groups/{s['twins'][t]['group']}/outcomes", lambda t: [("title", f"new {t}"), ("description", link)]),
    ("update_outcome", "PUT", lambda t: f"/api/v1/outcomes/{s['twins'][t]['outcome']}", lambda t: [("description", link)]),
    ("update_outcome_unlink", "PUT", lambda t: f"/api/v1/outcomes/{s['twins'][t]['outcome']}", lambda t: [("description", "<p>none</p>")]),
]
same = total = 0
for name, m, path, form in cases:
    a = send(rails, m, path("r"), form("r")); ra = assoc("r")
    b = send(rust, m, path("u"), form("u")); rb = assoc("u")
    total += 1
    if (a[0], norm(a[1], "r"), ra) == (b[0], norm(b[1], "u"), rb):
        same += 1
    else:
        print(f"DIFF {name}\n  rails {a[0]} {ra} {json.dumps(norm(a[1], 'r'))[:600]}\n  rust  {b[0]} {rb} {json.dumps(norm(b[1], 'u'))[:600]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
