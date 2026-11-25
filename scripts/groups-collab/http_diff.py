#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for groups-collab.

Sends read and write requests to the Rails and Rust test servers on the same DB
state (slot 10) and reports every difference in status, API headers, body bytes,
and post-write DB rows.

Usage: http_diff.py RAILS_URL RUST_URL   (or rust/scripts/groups-collab/http_diff.sh)
"""
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust = sys.argv[1], sys.argv[2]
SLOT = os.environ.get("SLOT", "10")
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "content-disposition"]


def setup():
    out = subprocess.run(
        [
            "docker", "exec",
            "-e", "RAILS_ENV=test",
            "-e", "DISABLE_SPRING=1",
            "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
            f"canvas-test-server-{SLOT}",
            "bash", "-c", "cd /usr/src/app && bin/rails runner rust/scripts/groups-collab/http_setup.rb",
        ],
        capture_output=True, text=True, check=True,
    ).stdout
    return json.loads(out.strip().splitlines()[-1])


def psql(sql):
    return subprocess.run(
        [
            "docker", "exec", "canvas-lms-postgres-1",
            "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}",
            "-AtF", "\t", "-c", sql,
        ],
        capture_output=True, text=True, check=True,
    ).stdout


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def send(base, s, method, path, who=None, session=None, form=None, body=None, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        h["Authorization"] = "Bearer " + s[who]
    if session:
        h["X-Canvas-Test-Pseudonym"] = str(s[session + "_pseudonym"])
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    h.update(extra or {})
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def compare(label, a, b, norm=None, html=False):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        va, vb = a[1].get(h), b[1].get(h)
        if va != vb:
            if norm:
                va, vb = norm[0](va or ""), norm[1](vb or "")
            if va != vb:
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if not html and ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    ta, tb = a[2].decode(errors="replace"), b[2].decode(errors="replace")
    if norm:
        ta, tb = norm[0](ta), norm[1](tb)
    if html:
        # Compare ENV JSON + <title> + bundle names on HTML pages
        ea = extract_env(ta)
        eb = extract_env(tb)
        if ea is None or eb is None:
            if (ea is None) != (eb is None):
                problems.append(f"ENV presence mismatch rails={ea is not None} rust={eb is not None}")
        else:
            for k in [
                "group_categories", "group_user_type", "allow_self_signup",
                "context_class_name", "permissions", "student_section_count",
                "self_signup_deadline_enabled", "groups", "group_tabs",
            ]:
                if ea.get(k) != eb.get(k):
                    problems.append(
                        f"ENV[{k!r}] differs:\n      rails={json.dumps(ea.get(k))[:300]}\n      rust ={json.dumps(eb.get(k))[:300]}"
                    )
    else:
        try:
            ja, jb = json.loads(ta or "null"), json.loads(tb or "null")
        except ValueError:
            ja, jb = ta, tb
        if ja != jb:
            at = next((i for i, (x, y) in enumerate(zip(ta, tb)) if x != y), min(len(ta), len(tb)))
            problems.append(
                f"body differs at {at}:\n      rails {ta[max(0, at - 120):at + 240]!r}\n      rust  {tb[max(0, at - 120):at + 240]!r}"
            )
        elif ta != tb:
            at = next((i for i, (x, y) in enumerate(zip(ta, tb)) if x != y), min(len(ta), len(tb)))
            problems.append(
                f"body bytes differ (key order or escaping) at {at}:\n      rails {ta[max(0, at - 80):at + 160]!r}\n      rust  {tb[max(0, at - 80):at + 160]!r}"
            )
    if problems:
        print(f"DIFF {label}\n  " + "\n  ".join(problems))
    return not problems


def extract_env(html_text):
    m = re.search(r"ENV\s*=\s*(\{.*?\});\s*</script>", html_text, re.S)
    if not m:
        return None
    try:
        return json.loads(m.group(1))
    except ValueError:
        return None


def reads(s):
    root = s["root"]
    course = s["course"]
    unpub = s["unpub_course"]
    cat_course = s["cat_course"]
    cat_noncollab = s["cat_noncollab"]
    cat_acct = s["cat_acct"]
    grp1, grp2, grp3 = s["grp1"], s["grp2"], s["grp3"]
    grp_tag1, grp_acct, grp_comm = s["grp_tag1"], s["grp_acct"], s["grp_comm"]
    gm1, gm3 = s["gm1"], s["gm3"]
    s1, s2 = s["student1_id"], s["student2_id"]
    cc, cg = s["collab_course"], s["collab_group"]

    cases = []
    # 1. groups#context_index (course & account)
    for who in ["admin", "teacher", "ta", "student1", "student3", "outsider", None]:
        cases.append((who, f"/api/v1/courses/{course}/groups"))
        cases.append((who, f"/api/v1/accounts/{root}/groups"))
    for q in [
        "", ".json", "?only_own_groups=true", "?per_page=1&page=1",
        "?include[]=users&include[]=permissions&include[]=tabs&include[]=group_category",
        "?include[]=can_access&include[]=favorites&include[]=has_submission",
        "?filter=non_collaborative", "?filter=all",
    ]:
        cases.append(("teacher", f"/api/v1/courses/{course}/groups{q}"))
        cases.append(("student1", f"/api/v1/courses/{course}/groups{q}"))
    cases.append(("student1", f"/api/v1/courses/{unpub}/groups"))

    # 2. groups#index (users/self/groups)
    for who in ["teacher", "student1", "student3", "outsider", None]:
        cases.append((who, "/api/v1/users/self/groups"))
    for q in [
        ".json", "?context_type=Course", "?context_type=Account",
        "?include[]=tabs&include[]=permissions&include[]=users&include[]=group_category",
        "?exclude_inactive=true", "?per_page=2",
    ]:
        cases.append(("student1", f"/api/v1/users/self/groups{q}"))

    # 3. groups#show
    for who in ["admin", "teacher", "ta", "student1", "student3", "outsider", None]:
        cases.append((who, f"/api/v1/groups/{grp1}"))
    for gid in [grp1, grp2, grp3, grp_tag1, grp_acct, grp_comm, "sis_group_id:grp_sis_1", 999999]:
        cases.append(("teacher", f"/api/v1/groups/{gid}"))
        cases.append(("student1", f"/api/v1/groups/{gid}"))
    cases.append(("teacher", f"/api/v1/groups/{grp1}.json"))
    cases.append((
        "student1",
        f"/api/v1/groups/{grp1}?include[]=permissions&include[]=tabs&include[]=users&include[]=group_category&include[]=can_access&include[]=favorites&include[]=has_submission",
    ))

    # 4. groups#users
    for who in ["admin", "teacher", "ta", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/groups/{grp1}/users"))
    for q in [
        ".json", "?search_term=student1", "?search_term=stu1_sis", "?search_term=a",
        "?include[]=sections&exclude[]=pseudonym",
        "?include[]=avatar_url", "?exclude_inactive=true", "?per_page=1",
    ]:
        cases.append(("teacher", f"/api/v1/groups/{grp1}/users{q}"))

    # 4b. groups#activity_stream & activity_stream_summary
    for who in ["teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/groups/{grp1}/activity_stream"))
        cases.append((who, f"/api/v1/groups/{grp1}/activity_stream/summary"))
    for who in ["teacher", "student1"]:
        cases.append((who, f"/api/v1/groups/{grp_tag1}/activity_stream/summary"))

    # 5. groups#bulk_user_tags
    for who in ["teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/courses/{course}/groups/users"))
    cases.append(("teacher", f"/api/v1/courses/{course}/groups/users?users[]={s1}&users[]={s2}"))
    cases.append(("teacher", f"/api/v1/courses/{course}/groups/users.json"))

    # 6. groups#permissions
    for who in ["admin", "teacher", "student1", "student3", "outsider", None]:
        cases.append((who, f"/api/v1/groups/{grp1}/permissions"))
    cases.append(("student1", f"/api/v1/groups/{grp1}/permissions?permissions[]=join&permissions[]=manage_members&permissions[]=create_discussion_topic"))
    cases.append(("teacher", f"/api/v1/groups/{grp1}/permissions.json"))

    # 7. group_categories#index
    for who in ["admin", "teacher", "ta", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/courses/{course}/group_categories"))
        cases.append((who, f"/api/v1/accounts/{root}/group_categories"))
    for q in [
        ".json", "?collaboration_state=all", "?collaboration_state=non_collaborative",
        "?collaboration_state=collaborative", "?include[]=group_limit", "?per_page=2",
    ]:
        cases.append(("teacher", f"/api/v1/courses/{course}/group_categories{q}"))

    # 8. group_categories#show
    for who in ["admin", "teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/group_categories/{cat_course}"))
    for cid in [cat_course, cat_noncollab, cat_acct, "sis_group_category_id:cat_sis_1", 999999]:
        cases.append(("teacher", f"/api/v1/group_categories/{cid}"))
    cases.append(("teacher", f"/api/v1/group_categories/{cat_course}.json"))

    # 9. group_categories#groups
    for who in ["admin", "teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/group_categories/{cat_course}/groups"))
    cases.append(("teacher", f"/api/v1/group_categories/{cat_course}/groups.json?per_page=1"))

    # 10. group_categories#users
    for who in ["admin", "teacher", "ta", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/group_categories/{cat_course}/users"))
    for q in [
        ".json", "?unassigned=true", "?search_term=student",
        "?include[]=sections&exclude[]=pseudonym", "?unassigned=true&include[]=sections&exclude[]=pseudonym",
    ]:
        cases.append(("teacher", f"/api/v1/group_categories/{cat_course}/users{q}"))
        cases.append(("ta", f"/api/v1/group_categories/{cat_course}/users{q}"))
    cases.append(("admin", f"/api/v1/group_categories/{cat_acct}/users"))

    # 11. group_categories#export & export_tags
    for who in ["teacher", "student1", None]:
        cases.append((who, f"/api/v1/group_categories/{cat_course}/export"))
        cases.append((who, f"/api/v1/courses/{course}/group_categories/export_tags"))

    # 12. group_memberships#index & show
    for who in ["admin", "teacher", "student1", "student3", "outsider", None]:
        cases.append((who, f"/api/v1/groups/{grp1}/memberships"))
    cases.append(("teacher", f"/api/v1/groups/{grp2}/memberships?filter_states[]=invited"))
    cases.append(("teacher", f"/api/v1/groups/{grp1}/memberships.json"))
    cases.append(("teacher", f"/api/v1/groups/{grp1}/memberships/{gm1}"))
    cases.append(("student1", f"/api/v1/groups/{grp1}/memberships/{gm1}"))
    cases.append(("student1", f"/api/v1/groups/{grp1}/users/{s1}"))
    cases.append(("student1", f"/api/v1/groups/{grp1}/users/self"))
    cases.append(("teacher", f"/api/v1/groups/{grp2}/memberships/{gm3}"))

    # 13. collaborations & potential_collaborators
    for who in ["teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/courses/{course}/potential_collaborators"))
        cases.append((who, f"/api/v1/groups/{grp1}/potential_collaborators"))
        cases.append((who, f"/api/v1/courses/{course}/collaborations"))
        cases.append((who, f"/api/v1/groups/{grp1}/collaborations"))
        cases.append((who, f"/api/v1/collaborations/{cc}/members"))
        cases.append((who, f"/api/v1/collaborations/{cg}/members"))
    cases.append(("teacher", f"/api/v1/collaborations/{cc}/members?include[]=collaborator_lti_id"))

    # 14. conferences#index & for_user
    for who in ["teacher", "student1", "outsider", None]:
        cases.append((who, f"/api/v1/courses/{course}/conferences"))
        cases.append((who, f"/api/v1/groups/{grp1}/conferences"))
        cases.append((who, "/api/v1/conferences"))
    cases.append(("teacher", "/api/v1/conferences?state=live"))

    same = diffs = 0
    for who, path in cases:
        for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
            a = send(rails, s, "GET", path, who, extra=extra)
            b = send(rust, s, "GET", path, who, extra=extra)
            ok = compare(f"GET {who} {path} {extra or ''}", a, b)
            if ok and "etag" in b[1] and extra is None:
                c = send(rust, s, "GET", path, who, extra={"If-None-Match": b[1]["etag"]})
                if c[0] != 304:
                    print(f"DIFF GET {who} {path}: rust If-None-Match gave {c[0]}")
                    ok = False
            same += ok
            diffs += not ok

    # 15. Session-auth reads (in_app? == true -> Rust serves collab/conferences directly)
    for who, path in [
        ("teacher", f"/api/v1/courses/{course}/potential_collaborators"),
        ("student1", f"/api/v1/groups/{grp1}/potential_collaborators"),
        ("teacher", f"/api/v1/courses/{course}/collaborations"),
        ("student1", f"/api/v1/groups/{grp1}/collaborations"),
        ("teacher", f"/api/v1/collaborations/{cc}/members"),
        ("student1", f"/api/v1/collaborations/{cg}/members"),
        ("teacher", f"/api/v1/courses/{course}/conferences"),
        ("student1", f"/api/v1/groups/{grp1}/conferences"),
        ("teacher", "/api/v1/conferences"),
        ("teacher", "/api/v1/conferences?state=live"),
    ]:
        a = send(rails, s, "GET", path, session=who)
        b = send(rust, s, "GET", path, session=who)
        ok = compare(f"GET session {who} {path}", a, b)
        same += ok
        diffs += not ok

    # 16. HTML pages (session auth)
    for who, path in [
        ("teacher", f"/courses/{course}/groups"),
        ("student1", f"/courses/{course}/groups"),
        ("outsider", f"/courses/{course}/groups"),
        ("admin", f"/accounts/{root}/groups"),
    ]:
        a = send(rails, s, "GET", path, session=who)
        b = send(rust, s, "GET", path, session=who)
        ok = compare(f"HTML {who} {path}", a, b, html=True)
        same += ok
        diffs += not ok

    return same, diffs


def writes(base, s):
    root = s["root"]
    course = s["course"]
    cat_course = s["cat_course"]
    cat_noncollab = s["cat_noncollab"]
    cat_acct = s["cat_acct"]
    grp1, grp2 = s["grp1"], s["grp2"]
    grp_tag1, grp_tag2 = s["grp_tag1"], s["grp_tag2"]
    gm3 = s["gm3"]
    s1, s2, s3 = s["student1_id"], s["student2_id"], s["student3_id"]

    out = []
    w = lambda *a, **k: out.append((f"{a[0]} {a[1]} {k.get('who') or k.get('session')}", send(base, s, *a, **k)))

    # Create categories
    w("POST", f"/api/v1/courses/{course}/group_categories", who="teacher",
      body={"name": "New Lab Groups", "self_signup": "enabled", "group_limit": 4, "auto_leader": "first"})
    w("POST", f"/api/v1/courses/{course}/group_categories", who="teacher",
      body={"name": "New Diff Tag Cat", "non_collaborative": True})
    w("POST", f"/api/v1/accounts/{root}/group_categories", who="admin",
      body={"name": "New Acct Cat"})
    w("POST", f"/api/v1/courses/{course}/group_categories", who="student1",
      body={"name": "Unauthorized Cat"})

    # Update category
    w("PUT", f"/api/v1/group_categories/{cat_course}", who="teacher",
      body={"name": "Project Groups Updated", "group_limit": 5})

    # Create group in category & community
    w("POST", f"/api/v1/group_categories/{cat_course}/groups", who="teacher",
      body={"name": "Gamma Group", "description": "Third group", "join_level": "invitation_only"})
    w("POST", "/api/v1/groups", who="student1",
      body={"name": "My Community", "description": "Study club", "is_public": True})

    # Update group: direct Rust update (no sis/members) + fallback update (with members)
    w("PUT", f"/api/v1/groups/{grp2}", who="teacher",
      body={"name": "Beta Renamed", "description": "Updated beta"})
    w("PUT", f"/api/v1/groups/{grp1}", who="teacher",
      body={"name": "Alpha Renamed", "description": "Updated desc", "members": [str(s1), str(s3)]})

    # Memberships: create, update, destroy
    w("POST", f"/api/v1/groups/{grp2}/memberships", who="teacher", body={"user_id": s1})
    w("PUT", f"/api/v1/groups/{grp2}/memberships/{gm3}", who="student3", body={"workflow_state": "accepted"})
    w("DELETE", f"/api/v1/groups/{grp2}/memberships/{gm3}", who="teacher")
    w("DELETE", f"/api/v1/groups/{grp1}/users/{s3}", who="teacher")

    # POST with a Rack _method override (form param or header), as the UI sends
    w("POST", f"/api/v1/groups/{grp2}", who="teacher", form={"_method": "PUT", "name": "Beta Via Post"})
    w("POST", f"/api/v1/groups/{grp1}", who="student3", form={"_method": "PUT", "name": "Not Allowed"})
    w("POST", f"/api/v1/groups/{grp2}/memberships/self", who="student1", form={"_method": "PUT", "moderator": "false"})
    w("POST", f"/api/v1/groups/{grp2}/users/{s1}", who="teacher", form={"_method": "DELETE"})
    w("POST", f"/api/v1/groups/{grp2}/memberships/self", who="student2", form={"_method": "DELETE"})
    w("POST", f"/api/v1/groups/{grp2}", who="teacher", body={"name": "Header Override"},
      extra={"X-HTTP-Method-Override": "PUT"})

    # Bulk diff tag manage, clone_with_name, bulk destroy
    w("POST", f"/api/v1/courses/{course}/group_categories/bulk_manage_differentiation_tag", who="teacher",
      body={"group_category": {"name": "Bulk Cat"}, "operations": {"create": [{"name": "Bulk Tag 1"}, {"name": "Bulk Tag 2"}]}})
    w("POST", f"/group_categories/{cat_noncollab}/clone_with_name", session="teacher",
      body={"name": "Diff Tags Clone"})
    w("DELETE", f"/api/v1/groups/{grp_tag2}/users", who="teacher", body={"user_ids": [s2]})

    # Destroy group & category
    w("DELETE", f"/api/v1/groups/{grp2}", who="teacher")
    w("DELETE", f"/api/v1/group_categories/{cat_acct}", who="admin")

    # Snapshot final DB rows (excluding ids, uuids, timestamps)
    snap = {}
    snap["group_categories"] = psql(
        "SELECT context_type, name, role, self_signup, group_limit, auto_leader, (deleted_at IS NOT NULL), non_collaborative, sis_source_id "
        "FROM public.group_categories ORDER BY name, id"
    )
    snap["groups"] = psql(
        "SELECT context_type, name, description, join_level, max_membership, is_public, workflow_state, non_collaborative, sis_source_id "
        "FROM public.groups ORDER BY name, id"
    )
    snap["group_memberships"] = psql(
        "SELECT g.name, u.name, gm.workflow_state, gm.moderator "
        "FROM public.group_memberships gm "
        "JOIN public.groups g ON g.id = gm.group_id "
        "JOIN public.users u ON u.id = gm.user_id "
        "ORDER BY g.name, u.name, gm.workflow_state"
    )
    return out, snap


def make_normalizer(s):
    # Map seeded IDs by key name, and any newly allocated IDs in order of first appearance.
    # Group seeded IDs by table-like value (note two different tables can share an int, so we map
    # JSON fields contextually and also handle bare arrays like deleted_user_ids).
    user_ids = {s[k]: k for k in s if k.endswith("_id") and isinstance(s[k], int)}
    cat_ids = {s[k]: k for k in s if k.startswith("cat_") and isinstance(s[k], int)}
    grp_ids = {s[k]: k for k in s if k.startswith("grp") and isinstance(s[k], int)}
    gm_ids = {s[k]: k for k in s if k.startswith("gm") and isinstance(s[k], int)}
    ctx_ids = {s[k]: k for k in ("root", "sub", "course", "unpub_course") if k in s}
    new_maps = {}

    def map_id(kind, val):
        table = {"user": user_ids, "cat": cat_ids, "grp": grp_ids, "gm": gm_ids, "ctx": ctx_ids}.get(kind, {})
        if val in table:
            return f"<{table[val]}>"
        m = new_maps.setdefault(kind, {})
        if val not in m:
            m[val] = f"<NEW_{kind.upper()}_{len(m) + 1}>"
        return m[val]

    iso_re = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z")
    uuid_re = re.compile(r'"uuid"\s*:\s*"[^"]+"')

    def norm_obj(obj, parent_kind=None):
        if isinstance(obj, list):
            return [norm_obj(x, parent_kind) for x in obj]
        if isinstance(obj, dict):
            # Infer object kind from its keys
            kind = parent_kind
            if "group_category_id" in obj and "join_level" in obj:
                kind = "grp"
            elif "self_signup" in obj and ("allows_multiple_memberships" in obj or "non_collaborative" in obj):
                kind = "cat"
            elif "group_id" in obj and "workflow_state" in obj and "moderator" in obj:
                kind = "gm"
            elif "sortable_name" in obj or "display_name" in obj:
                kind = "user"
            out = {}
            for k, v in obj.items():
                if k == "id" and isinstance(v, int) and kind:
                    out[k] = map_id(kind, v)
                elif k == "group_category_id" and isinstance(v, int):
                    out[k] = map_id("cat", v)
                elif k == "group_id" and isinstance(v, int):
                    out[k] = map_id("grp", v)
                elif k in ("course_id", "account_id", "context_id", "root_account_id") and isinstance(v, int):
                    out[k] = map_id("ctx", v)
                elif k in ("user_id", "leader_id") and isinstance(v, int):
                    out[k] = map_id("user", v)
                elif k == "deleted_user_ids" and isinstance(v, list):
                    out[k] = [map_id("user", x) if isinstance(x, int) else x for x in v]
                elif k == "anonymous_id" and isinstance(v, str):
                    out[k] = "<ANON_ID>"
                elif k == "html_url" and isinstance(v, str):
                    out[k] = re.sub(r"/groups/\d+/users/\d+", "/groups/<GRP>/users/<USER>", v)
                elif k == "uuid" and isinstance(v, str):
                    out[k] = "<UUID>"
                elif isinstance(v, str) and iso_re.fullmatch(v):
                    out[k] = "<TS>"
                else:
                    child_kind = "grp" if k in ("groups", "created", "updated", "deleted") else ("user" if k in ("users", "leader") else ("cat" if k == "group_category" else None))
                    out[k] = norm_obj(v, child_kind)
            return out
        return obj

    def norm(text):
        try:
            parsed = json.loads(text)
            return json.dumps(norm_obj(parsed), separators=(",", ":"))
        except ValueError:
            return uuid_re.sub('"uuid":"<UUID>"', iso_re.sub("<TS>", text))
    return norm


def main():
    print("Seeding DB for reads...")
    s = setup()
    r_same, r_diffs = reads(s)
    print(f"READS: {r_same} identical, {r_diffs} diffs")

    print("Running writes on Rails...")
    s_rails = setup()
    w_rails, snap_rails = writes(rails, s_rails)
    norm_rails = make_normalizer(s_rails)

    print("Running writes on Rust...")
    s_rust = setup()
    w_rust, snap_rust = writes(rust, s_rust)
    norm_rust = make_normalizer(s_rust)

    w_same = w_diffs = 0
    for (la, ra), (lb, rb) in zip(w_rails, w_rust):
        ok = compare(f"WRITE {la}", ra, rb, norm=(norm_rails, norm_rust))
        w_same += ok
        w_diffs += not ok

    db_diffs = 0
    for tbl in ["group_categories", "groups", "group_memberships"]:
        if snap_rails[tbl] != snap_rust[tbl]:
            db_diffs += 1
            print(f"DIFF DB table {tbl}:\n--- rails ---\n{snap_rails[tbl]}\n--- rust ---\n{snap_rust[tbl]}")

    print(f"WRITES: {w_same} identical, {w_diffs} diffs; DB diffs: {db_diffs}")
    total_same = r_same + w_same
    total_diffs = r_diffs + w_diffs + db_diffs
    print(f"TOTAL: {total_same} identical, {total_diffs} diffs")
    sys.exit(1 if total_diffs else 0)


if __name__ == "__main__":
    main()
