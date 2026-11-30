#!/usr/bin/env python3
"""Wave 14 (version YAML compared as a sorted line set minus zone lines:
the shared page encoder orders keys and writes zones without anchors) modules-migrations parity diff. Rails gets course a, Rust course b.
Usage: diff.py RAILS_URL RUST_URL SETUP_JSON PSQL_CMD"""

import difflib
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
        data = urllib.parse.urlencode(form, doseq=True).encode()
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req)
        return r.status, r.read().decode(), dict(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), dict(e.headers)


def sql(q):
    out = ""
    for stmt in filter(str.strip, q.split(";")):
        r = subprocess.run(psql.split() + ["-At", "-c", stmt], capture_output=True, text=True)
        out += r.stdout + r.stderr
    return out


same = diffs = 0


def report(name, a, b):
    global same, diffs
    if a == b:
        same += 1
        print(f"SAME {name}")
    else:
        diffs += 1
        fa0, fb0 = json.dumps(a), json.dumps(b)
        i = next((k for k, (x, y) in enumerate(zip(fa0, fb0)) if x != y), None)
        if i is not None:
            print("FIRST DIFF rails:", fa0[max(0, i - 200):i + 200])
            print("FIRST DIFF rust: ", fb0[max(0, i - 200):i + 200])
        fa = json.dumps(a, indent=1).replace("\\n", "\n").splitlines()
        fb = json.dumps(b, indent=1).replace("\\n", "\n").splitlines()
        print(f"DIFF {name}")
        print("\n".join(list(difflib.unified_diff(fa, fb, "rails", "rust", n=1, lineterm=""))[:80]))


def norm_ids(t):
    return re.sub(r'"(id|completed|context_module_id|content_id|created_at|updated_at)":(\[[^\]]*\]|"[^"]*"|\d+|null)', r'"\1":"<N>"', t)


def batch_rows(c):
    return sql(f"""
      SELECT name, workflow_state, position FROM context_modules WHERE context_id = {c} ORDER BY position;
      SELECT t.title, t.workflow_state, t.position, (SELECT name FROM context_modules m WHERE m.id = t.context_module_id)
        FROM content_tags t WHERE t.context_id = {c} AND t.tag_type = 'context_module' ORDER BY t.context_module_id, t.position;
      SELECT p.title, p.workflow_state, p.user_id IS NOT NULL, p.revised_at IS NOT NULL,
        (SELECT count(*) FROM versions v WHERE v.versionable_type = 'WikiPage' AND v.versionable_id = p.id),
        (SELECT md5(string_agg(l, '|' ORDER BY l)) FROM versions v,
           regexp_split_to_table(regexp_replace(v.yaml, '[0-9]', '', 'g'), E'\n') l
         WHERE v.versionable_type = 'WikiPage' AND v.versionable_id = p.id
           AND l !~ '^ +(zone|name):')
        FROM wiki_pages p JOIN courses co ON co.wiki_id = p.wiki_id WHERE co.id = {c} ORDER BY p.title""")


for step in (["publish"], ["unpublish"], ["publish", "skip"], ["unpublish", "student"]):
    res = []
    for base, bc in ((rails, s["batch"][0]), (rust, s["batch"][1])):
        form = {"event": step[0], "module_ids[]": bc["ids"]}
        if "skip" in step:
            form["skip_content_tags"] = "true"
        who = "student" if "student" in step else "teacher"
        st, body, _ = send(base, "PUT", f"/api/v1/courses/{bc['course']}/modules", who, form)
        res.append([st, norm_ids(body), batch_rows(bc["course"])])
    report(f"batch_update {' '.join(step)}", res[0], res[1])
print(res[0][2])


def strip(t):
    # setup builds course a then b, so timestamps can differ by a second
    t = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', '<T>', t)
    t = re.sub(r'"(scoring_range_id|assignment_set_id|assignment_id|selected_set_id|assignment_group_id|context_id)":\d+', r'"\1":"<N>"', t)
    t = re.sub(r'"lti_context_id":"[^"]*"', '"lti_context_id":"<U>"', t)
    t = re.sub(r'"prerequisite_module_ids":\[[\d,]*\]', '"prerequisite_module_ids":"<N>"', t)
    t = re.sub(r'"folder_id":\d+', '"folder_id":"<N>"', re.sub(r'(attachment|wiki_page)_\d+', r'\1_<N>', t))
    return re.sub(r'"(id|url|html_url|created_at|updated_at|context_id|content_id|module_id|page_url|external_url)":("[^"]*"|\d+|null)', r'"\1":"<N>"',
                  re.sub(r'(courses|modules|module|items|context_module)[/_]\d+', r'\1_<N>', t))


for who in ("student", "teacher"):
    for i in range(3):
        res = []
        for base, gc in ((rails, s["gated"][0]), (rust, s["gated"][1])):
            st, body, _ = send(base, "GET", f"/api/v1/courses/{gc['course']}/modules/{gc['mods'][i]}/items?include[]=content_details", who)
            res.append([st, strip(body)])
        report(f"items content_details {who} mod{i}", res[0], res[1])

for i in range(2):
    for last in ("first", "last"):
        res = []
        for base, gc in ((rails, s["gated"][0]), (rust, s["gated"][1])):
            st, body, h = send(base, "GET", f"/courses/{gc['course']}/modules/{gc['empty'][i]}/items/{last}", "student", accept="text/html")
            loc = strip(h.get("Location", ""))
            cookie = h.get("Set-Cookie", "").split(";")[0]
            # the flash shows on the next page that reads the session
            r = urllib.request.Request(base + f"/courses/{gc['course']}/modules", headers={
                "Host": "www.example.com", "Cookie": cookie, "Accept": "text/html",
                "X-Canvas-Test-Pseudonym": str(s["student_pid"])})
            try:
                page = opener.open(r).read().decode()
            except urllib.error.HTTPError as e:
                page = e.read().decode()
            flash = re.findall(r"There are no items[^<]*", page)
            res.append([st, loc, re.sub(r"\d+", "N", body), flash, bool(cookie)])
        report(f"module_redirect empty {i} {last}", res[0], res[1])


def disc_rows(c):
    return sql(f"""
      SELECT t.title, t.workflow_state, t.position, t.indent, t.content_type, (SELECT name FROM context_modules m WHERE m.id = t.context_module_id)
        FROM content_tags t WHERE t.context_id = {c} AND t.tag_type = 'context_module' ORDER BY t.context_module_id, t.position;
      SELECT d.title, d.could_be_locked, (SELECT count(*) FROM stream_items si WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = d.id)
        FROM discussion_topics d WHERE d.context_id = {c} ORDER BY d.title""")


for name, mod, ti, who in (("published topic", "pub", 0, "teacher"), ("draft topic", "pub", 1, "teacher"),
                           ("topic in unpublished module", "unpub", 2, "teacher"), ("student refused", "pub", 2, "student")):
    res = []
    for base, dc in ((rails, s["disc"][0]), (rust, s["disc"][1])):
        form = {"module_item[type]": "Discussion", "module_item[content_id]": dc["topics"][ti]}
        st, body, _ = send(base, "POST", f"/api/v1/courses/{dc['course']}/modules/{dc[mod]}/items", who, form)
        res.append([st, strip(body), disc_rows(dc["course"])])
    report(f"items create {name}", res[0], res[1])


def prog_rows(c):
    return sql(f"""SELECT m.name, p.workflow_state, p.current_position, p.requirements_met
      FROM context_module_progressions p JOIN context_modules m ON m.id = p.context_module_id
      WHERE m.context_id = {c} ORDER BY m.position""")


def file_norm(t):
    t = re.sub(r'(verifier|uuid|sf_verifier)=[^"&\\]*', r'\1=<V>', t)
    t = re.sub(r'"(uuid|filename|display_name)":"[^"]*"', r'"\1":"<S>"', t)
    return strip(re.sub(r'files/\d+', 'files/<N>', t))


for who in ("student", "teacher"):
    for fi in range(2):
        res = []
        for base, gf in ((rails, s["gfile"][0]), (rust, s["gfile"][1])):
            st, body, _ = send(base, "GET", f"/api/v1/files/{gf['files'][fi]}", who)
            res.append([st, file_norm(body), prog_rows(gf["course"])])
        report(f"files show gated {who} {fi}", res[0], res[1])


def env_keys(body, keys):
    m = re.search(r"ENV = (\{.*?\});", body, re.S)
    e = json.loads(m.group(1)) if m else {}
    return {k: e.get(k) for k in keys}


for cid in s["imp"]:
    ra = send(rails, "GET", f"/courses/{cid}/content_migrations", "teacher", accept="text/html")
    rb = send(rust, "GET", f"/courses/{cid}/content_migrations", "teacher", accept="text/html")
    keys = ("EXTERNAL_TOOLS", "SELECT_OPTIONS", "UPLOAD_LIMIT", "SHOW_SELECT")
    report(f"legacy import page {cid}", [ra[0], env_keys(ra[1], keys)], [rb[0], env_keys(rb[1], keys)])
print(sql("SELECT id, lti_context_id IS NOT NULL FROM courses ORDER BY id DESC LIMIT 2"))


for who in ("student", "teacher"):
    res = []
    for base, gp in ((rails, s["gpage"][0]), (rust, s["gpage"][1])):
        out = []
        st, body, _ = send(base, "GET", f"/api/v1/courses/{gp['course']}/modules?include[]=items&include[]=content_details", who)
        out.append([st, strip(body)])
        for m in gp["mods"]:
            st, body, _ = send(base, "GET", f"/api/v1/courses/{gp['course']}/modules/{m}?include[]=items&include[]=content_details", who)
            out.append([st, strip(body)])
        out.append(prog_rows(gp["course"]))
        res.append(out)
    report(f"modules content_details wiki pages {who}", res[0], res[1])


for who in ("student", "teacher"):
    res = []
    for base, cy in ((rails, s["cyoe"][0]), (rust, s["cyoe"][1])):
        st, body, _ = send(base, "GET", f"/api/v1/courses/{cy['course']}/module_item_sequence?asset_type=Assignment&asset_id={cy['trigger']}", who)
        res.append([st, strip(body)])
        if base == rails and who == "student":
            open("/tmp/w14mm-cyoe-rails.json", "w").write(body)
    report(f"item_sequence mastery path {who}", res[0], res[1])

print(f"{same} of {same + diffs} identical")
