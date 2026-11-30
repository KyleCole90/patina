#!/usr/bin/env python3
"""Parity diff for migrators (migration_selection tools), the modules index
401 page, and reorder_items in a paced course (rows compared).
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON PSQL_CMD"""

import json
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust, s, psql = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def send(base, method, path, who, form=None, accept="application/json"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(s[f"{who}_pid"]), "Accept": accept}
    data = None
    if form is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(form).encode()
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def sql(q):
    out = ""
    for stmt in filter(str.strip, q.split(";")):
        r = subprocess.run(psql.split() + ["-At", "-c", stmt], capture_output=True, text=True)
        out += r.stdout + r.stderr
    return out


def norm_ids(t):
    t = re.sub(r'"context_code":"course_\d+"', '"context_code":"course_<N>"', t)
    return re.sub(r'"(id|context_module_id|content_id|created_at|updated_at|context_id)":("[^"]*"|\d+|null)', r'"\1":"<N>"', t)


def html_main(body):
    # the page minus per-request tokens and asset fingerprints
    m = re.search(r'<div id="unauthorized_message".*?</div>', body, re.S)
    env = re.search(r"ENV = (\{.*?\});", body, re.S)
    title = re.search(r"<title>(.*?)</title>", body, re.S)
    e = json.loads(env.group(1)) if env else None
    if e:
        for k in ("csp", "DOMAIN_ROOT_ACCOUNT_UUID", "page_view_update_url", "ping_url", "RAILS_ENVIRONMENT"):
            e.pop(k, None)
    return {"msg": m and m.group(0), "title": title and title.group(1), "env": e,
            "crumbs": re.findall(r'<a href="([^"]*)"[^>]*><span class="ellipsible">', body)}


same = diffs = 0


def report(name, a, b):
    global same, diffs
    if a == b:
        same += 1
        print(f"SAME {name}")
    else:
        diffs += 1
        import difflib
        fa = json.dumps(a, indent=1).replace("\\n", "\n").splitlines()
        fb = json.dumps(b, indent=1).replace("\\n", "\n").splitlines()
        print(f"DIFF {name}")
        print("\n".join(list(difflib.unified_diff(fa, fb, "rails", "rust", n=1, lineterm=""))[:60]))


for cid in (s["mig"], s["plain"]):
    p = f"/api/v1/courses/{cid}/content_migrations/migrators"
    ra = send(rails, "GET", p, "teacher")
    rb = send(rust, "GET", p, "teacher")
    report(f"migrators {cid}", [ra[0], json.loads(ra[1])], [rb[0], json.loads(rb[1])])
p = f"/api/v1/courses/{s['mig']}/content_migrations/migrators"
report("migrators outsider", send(rails, "GET", p, "outsider")[0], send(rust, "GET", p, "outsider")[0])

for cid in (s["plain"],):
    p = f"/courses/{cid}/modules"
    ra = send(rails, "GET", p, "outsider", accept="text/html")
    rb = send(rust, "GET", p, "outsider", accept="text/html")
    report(f"modules index outsider {cid}", [ra[0], html_main(ra[1])], [rb[0], html_main(rb[1])])


def export_page(body):
    m = re.search(r"<div>\n  <h1>Content Exports</h1>.*?\n</div>\n", body, re.S)
    t = m.group(0) if m else None
    if t:
        t = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="<T>"', t)
    h = html_main(body)
    h.pop("msg")
    return {"main": t, **h, "active": re.findall(r'<a [^>]*class="[^"]*active[^"]*"[^>]*>', body)}


for cid in (s["plain"], s["warned"]):
    p = f"/courses/{cid}/content_exports"
    ra = send(rails, "GET", p, "teacher", accept="text/html")
    rb = send(rust, "GET", p, "teacher", accept="text/html")
    report(f"content_exports index {cid}", [ra[0], export_page(ra[1])], [rb[0], export_page(rb[1])])


sys.path.insert(0, __file__.rsplit("/", 1)[0])
from dom_norm import env_diff, env_of, parse_page  # noqa: E402

for who in ("teacher", "student"):
    p = f"/courses/{s['gp']}/modules"
    ra = send(rails, "GET", p, who, accept="text/html")
    rb = send(rust, "GET", p, who, accept="text/html")
    d = env_diff(env_of(ra[1]), env_of(rb[1]))
    d = [x for x in d if not re.match(r"ENV\.(csp|DOMAIN_ROOT_ACCOUNT_UUID|page_view_update_url|ping_url)", x)]
    report(f"modules index grading periods {who}", [ra[0], parse_page(ra[1]), d], [rb[0], parse_page(rb[1]), []])


def override_rows(m):
    return sql(f"""
      SELECT o.set_type, o.title, o.workflow_state, (SELECT name FROM groups g WHERE g.id = o.set_id AND o.set_type = 'Group'),
        (SELECT string_agg(u.name || ':' || s.workflow_state || ':' || (s.root_account_id IS NOT NULL)::text, ',' ORDER BY u.name)
         FROM assignment_override_students s JOIN users u ON u.id = s.user_id WHERE s.assignment_override_id = o.id),
        (SELECT count(*) FROM versions v WHERE v.versionable_type = 'AssignmentOverride' AND v.versionable_id = o.id),
        (SELECT md5(string_agg(v.number || regexp_replace(v.yaml, '[0-9]', '', 'g'), '|' ORDER BY v.number))
         FROM versions v WHERE v.versionable_type = 'AssignmentOverride' AND v.versionable_id = o.id)
      FROM assignment_overrides o WHERE o.context_module_id = {m} ORDER BY o.set_type, o.title, o.id""")


def convert(base, m, who="teacher"):
    p = f"/api/v1/courses/{s['tagc']}/modules/{m}/assignment_overrides/convert_tag_overrides"
    return send(base, "PUT", p, who, {})


for who in ("tag_student", "outsider"):
    report(f"convert_tag_overrides {who}", convert(rails, s["tag_mods"][0], who)[0], convert(rust, s["tag_mods"][1], who)[0])
report("convert_tag_overrides missing module", convert(rails, 999999)[0], convert(rust, 999999)[0])
for name, ms in (("tags", s["tag_mods"]), ("no tags", s["empty_mods"])):
    ra = convert(rails, ms[0])
    rb = convert(rust, ms[1])
    report(f"convert_tag_overrides {name}", [ra, override_rows(ms[0])], [rb, override_rows(ms[1])])
print(override_rows(s["tag_mods"][0]))


def stream_rows(tid):
    return sql(f"""
      SELECT i.asset_type, substring(i.data from 'could_be_locked: (\w+)'),
        substring(i.data from 'workflow_state: "?(\w+)'),
        (SELECT string_agg(u.name || ':' || sii.hidden::text || ':' || sii.workflow_state, ',' ORDER BY u.name)
         FROM stream_item_instances sii JOIN users u ON u.id = sii.user_id WHERE sii.stream_item_id = i.id)
      FROM stream_items i WHERE i.asset_type = 'DiscussionTopic' AND i.asset_id = {tid};
      SELECT 'tag', workflow_state, title, position FROM content_tags WHERE content_type = 'DiscussionTopic' AND content_id = {tid} ORDER BY position, id""")


for mod, top in (("pub", "plain"), ("pub", "draft"), ("pub", "sect"), ("unpub", "plain"), ("later", "draft"), ("later", "sect"), ("pub", "graded")):
    res = []
    for base, k in ((rails, "a"), (rust, "b")):
        tc = s["topic_cases"][k]
        st, body = send(base, "POST", f"/courses/{s['topc']}/modules/{tc['mods'][mod]}/items", "teacher",
                        {"item[type]": "discussion_topic", "item[id]": tc["tops"][top], "item[indent]": "0"})
        body = re.sub(r'(Plain|Draft|Sect|Graded|Pub|Unpub|Later) [ab]\b', r'\1 <K>', norm_ids(body))
        body = re.sub(r'"(publishable_id|assignment_id)":\d+', r'"\1":"<N>"', body)
        body = re.sub(r'/(courses|discussion_topics|modules|items|assignments)/\d+', r'/\1/<N>', body)
        rows = re.sub(r'(Plain|Draft|Sect|Graded) [ab]\b', r'\1 <K>', stream_rows(tc["tops"][top]))
        res.append([st, body, rows])
    if res[0] != res[1]:
        for i, side in enumerate(("rails", "rust")):
            open(f"/tmp/w13mm2-{top}-{mod}-{side}.json", "w").write(json.dumps(json.loads(res[i][1]), indent=1, sort_keys=True) + "\n" + res[i][2])
    report(f"add_item topic {top} in {mod}", res[0], res[1])


def dup_rows(c):
    return sql(f"""
      SELECT t.title, t.position, t.workflow_state, t.indent, t.content_type FROM content_tags t
      WHERE t.context_id = {c} AND t.context_type = 'Course' AND t.tag_type = 'context_module' ORDER BY t.position, t.title;
      SELECT a.title, a.type, a.workflow_state, a.position, a.points_possible, a.duplicate_of_id IS NOT NULL, a.could_be_locked,
        a.peer_review_count, a.grading_type, a.sub_assignment_tag, a.submission_types, a.has_sub_assignments,
        (SELECT t.title FROM discussion_topics t WHERE t.assignment_id = a.id), a.due_at IS NOT NULL, a.due_at - a.created_at > interval '4 days', a.parent_assignment_id IS NOT NULL,
        (SELECT p.title FROM assignments p WHERE p.id = a.parent_assignment_id), a.lti_context_id IS NOT NULL,
        (SELECT count(*) FROM versions v WHERE v.versionable_type = 'Assignment' AND v.versionable_id = a.id),
        (SELECT md5(string_agg(v.number || regexp_replace(regexp_replace(v.yaml, '''?[0-9a-f]{{8}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{12}}''?', 'U', 'g'), '[0-9]', '', 'g'), '|' ORDER BY v.number))
         FROM versions v WHERE v.versionable_type = 'Assignment' AND v.versionable_id = a.id),
        (SELECT count(*) FROM post_policies p WHERE p.assignment_id = a.id),
        (SELECT count(*) FROM submissions s WHERE s.assignment_id = a.id)
      FROM assignments a WHERE a.context_id = {c} AND a.context_type = 'Course' ORDER BY a.title, a.type, a.sub_assignment_tag, a.duplicate_of_id IS NOT NULL;
      SELECT 'page', w.title, w.url, w.workflow_state, w.user_id IS NOT NULL, regexp_replace(w.body, '[0-9]', '', 'g'),
        (SELECT count(*) FROM attachment_associations aa WHERE aa.context_type = 'WikiPage' AND aa.context_id = w.id),
        (SELECT string_agg(coalesce(aa.user_id::text, '-') || coalesce(aa.context_concern, '') , ',') FROM attachment_associations aa WHERE aa.context_type = 'WikiPage' AND aa.context_id = w.id),
        (SELECT count(*) FROM versions v WHERE v.versionable_type = 'WikiPage' AND v.versionable_id = w.id),
        (SELECT md5(string_agg(v.number || regexp_replace(regexp_replace(v.yaml, '^ *(utc|zone|name):.*\n', '', 'gn'), '[0-9]', '', 'g'), '|')) FROM versions v WHERE v.versionable_type = 'WikiPage' AND v.versionable_id = w.id),
        (SELECT count(*) FROM wiki_page_lookups l WHERE l.wiki_page_id = w.id)
      FROM wiki_pages w WHERE w.context_id = {c} AND w.context_type = 'Course' ORDER BY w.title;
      SELECT 'topic', t.title, (SELECT a.title FROM assignments a WHERE a.id = t.assignment_id), (SELECT a.title FROM assignments a WHERE a.id = t.old_assignment_id), t.reply_to_entry_required_count, t.workflow_state, t.pinned, t.position, t.user_id IS NOT NULL, t.message, t.could_be_locked, t.last_reply_at IS NULL,
        (SELECT string_agg(p.workflow_state || ':' || p.subscribed::text, ',') FROM discussion_topic_participants p WHERE p.discussion_topic_id = t.id),
        (SELECT count(*) FROM attachment_associations aa WHERE aa.context_type = 'DiscussionTopic' AND aa.context_id = t.id),
        (SELECT count(*) FROM stream_items si WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = t.id)
      FROM discussion_topics t WHERE t.context_id = {c} AND t.context_type = 'Course' ORDER BY t.title""")


def dup_norm(body):
    body = norm_ids(body)
    body = re.sub(r'"(publishable_id|assignment_id|context_code)":("[^"]*"|\d+)', r'"\1":"<N>"', body)
    body = re.sub(r'/(courses|assignments|modules|items)/\d+', r'/\1/<N>', body)
    return re.sub(r'"id":\d+', '"id":"<N>"', body)


for name, key, who in (("graded topic", "gt", "teacher"), ("page", "pg", "teacher"), ("topic", "tp", "teacher"), ("pinned topic", "pin", "teacher"),
                       ("page again", "pg", "teacher"), ("peer review", "pr", "teacher"), ("hw", "hw", "teacher"), ("copy of copy", "essay", "teacher"), ("hw again", "hw", "teacher"),
                       ("attachment", "att", "teacher"), ("student", "hw", "dup_student")):
    res = []
    for base, k in ((rails, 0), (rust, 1)):
        dc = s["dup_cases"][k]
        st, body = send(base, "POST", f"/api/v1/courses/{dc['course']}/modules/items/{dc[key]}/duplicate", who, {})
        res.append([st, dup_norm(body), dup_rows(dc["course"])])
    if res[0] != res[1]:
        for i, side in enumerate(("rails", "rust")):
            open(f"/tmp/w13mm2-dup-{key}-{side}.txt", "w").write(json.dumps(res[i], indent=1))
    report(f"duplicate item {name}", res[0], res[1])


for key in ("ha", "hp"):
    res = []
    for base, k in ((rails, 0), (rust, 1)):
        dc = s["dup_cases"][k]
        st, body = send(base, "POST", f"/api/v1/courses/{dc['hz']}/modules/items/{dc['hz_tags'][key]}/duplicate", "teacher", {})
        rows = dup_rows(dc["hz"]) + sql(f"""
          SELECT 'dur', d.duration, coalesce(a.title, w.title, t.title), d.root_account_id IS NOT NULL
          FROM estimated_durations d LEFT JOIN assignments a ON a.id = d.assignment_id
          LEFT JOIN wiki_pages w ON w.id = d.wiki_page_id LEFT JOIN discussion_topics t ON t.id = d.discussion_topic_id
          WHERE coalesce(a.context_id, w.context_id, t.context_id) = {dc['hz']} ORDER BY 3""")
        res.append([st, dup_norm(body), rows])
    if res[0] != res[1]:
        for i, side in enumerate(("rails", "rust")):
            open(f"/tmp/w13mm3-hz-{key}-{side}.txt", "w").write(json.dumps(res[i], indent=1))
    report(f"duplicate horizon item {key}", res[0], res[1])


def mod_rows(c):
    return sql(f"""
      SELECT m.name, m.position, m.workflow_state, m.require_sequential_progress, m.prerequisites, m.completion_requirements,
        m.completion_events, m.requirement_count,
        (SELECT string_agg(t.title || ':' || t.position || ':' || t.workflow_state || ':' || coalesce(t.indent, -1) || ':' ||
                           coalesce(t.url, '') || ':' || coalesce(t.new_tab::text, ''), ',' ORDER BY t.position, t.title)
         FROM content_tags t WHERE t.context_module_id = m.id)
      FROM context_modules m WHERE m.context_id = {c} AND m.context_type = 'Course' ORDER BY m.position, m.name""") + dup_rows(c)


for name, key, who in (("checkpointed module", "checked", "teacher"), ("mixed module", "mixed", "teacher"), ("module", "dup_mod", "teacher"), ("module again", "dup_mod", "teacher"),
                       ("quiz module", "quiz_mod", "teacher"), ("module student", "dup_mod", "dup_student")):
    res = []
    for base, k in ((rails, 0), (rust, 1)):
        dc = s["dup_cases"][k]
        st, body = send(base, "POST", f"/api/v1/courses/{dc['course']}/modules/{dc[key]}/duplicate", who, {})
        res.append([st, dup_norm(body), mod_rows(dc["course"])])
    if res[0] != res[1]:
        for i, side in enumerate(("rails", "rust")):
            open(f"/tmp/w13mm2-mdup-{key}-{side}.txt", "w").write(json.dumps(res[i], indent=1))
    report(f"duplicate {name}", res[0], res[1])


def pace_rows(c):
    return sql(f"""
      SELECT p.workflow_state, t.position, t.title, i.duration
      FROM course_pace_module_items i JOIN course_paces p ON p.id = i.course_pace_id
      JOIN content_tags t ON t.id = i.module_item_id WHERE p.course_id = {c} ORDER BY t.position, t.title;
      SELECT 'progress', workflow_state, tag, (SELECT count(*) FROM course_paces cp WHERE cp.id = context_id AND cp.workflow_state='active')
      FROM progresses WHERE context_type = 'CoursePace' AND context_id IN (SELECT id FROM course_paces WHERE course_id = {c});
      SELECT 'job', tag, strand IS NULL, singleton LIKE 'course_pace_publish:%', round(extract(epoch FROM run_at - created_at))
      FROM delayed_jobs WHERE singleton LIKE 'course_pace_publish:%' AND (split_part(singleton, ':', 2)::bigint % 10000000000000) IN (SELECT id FROM course_paces WHERE course_id = {c});
      SELECT 'tag', title, position, (SELECT name FROM context_modules m WHERE m.id = context_module_id) FROM content_tags WHERE context_id = {c} AND tag_type = 'context_module' ORDER BY title""")


for side, base, k in (("rails", rails, 0), ("rust", rust, 1)):
    pc = s["paced"][k]
    st, body = send(base, "POST", f"/courses/{pc['course']}/modules/{pc['mod']}/reorder", "teacher", {"order": pc["order"]})
    s["paced"][k]["res"] = [st, norm_ids(body), pace_rows(pc["course"])]
a, b = s["paced"][0]["res"], s["paced"][1]["res"]
report("reorder_items paced status+body", a[:2], b[:2])
report("reorder_items paced rows", a[2], b[2])
print(a[2])

print(f"{same} of {same + diffs} identical")
