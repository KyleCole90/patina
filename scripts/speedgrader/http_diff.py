#!/usr/bin/env python3
"""Gate 1 HTTP parity harness for route group `speedgrader` (all 10 actions).

Compares Rails (canvas-test-server-8) vs Rust (canvas-rust-test-server-8)
across reads, writes (on twin courses), HTML, JSON, refused users, and
explicit identity-hiding assertions for moderated & anonymous grading.
"""

import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

RAILS = os.environ.get("RAILS_URL", "http://127.0.0.1:3008")
RUST = os.environ.get("RUST_URL", "http://127.0.0.1:3108")
FIXTURES_PATH = os.environ.get("FIXTURES_JSON", "/scratch/sg-parity/fixtures.json")

PASS = 0
FAIL = 0
DIFFS = []


def req(base, method, path, pseudonym=None, headers=None, body=None, json_body=None):
    url = base.rstrip("/") + path
    hdrs = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
    }
    if pseudonym is not None:
        hdrs["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if headers:
        hdrs.update(headers)
    data = None
    if json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        hdrs.setdefault("Content-Type", "application/json")
    elif body is not None:
        data = body.encode("utf-8") if isinstance(body, str) else body
        hdrs.setdefault("Content-Type", "application/x-www-form-urlencoded")
    r = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(r, timeout=20) as resp:
            return resp.status, dict(resp.headers), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode("utf-8", "replace")


def parse_json_loose(body):
    s = body
    if s.startswith("while(1);"):
        s = s[len("while(1);"):]
    return json.loads(s)


def norm_json(val, ignore_keys=()):
    if isinstance(val, dict):
        return {
            k: ("<NORM>" if k in ignore_keys else norm_json(v, ignore_keys))
            for k, v in val.items()
        }
    if isinstance(val, list):
        return [norm_json(x, ignore_keys) for x in val]
    return val


ID_KEYS = {
    "id", "course_id", "assignment_id", "submission_id", "rubric_id",
    "rubric_association_id", "selected_provisional_grade_id", "provisional_grade_id",
    "artifact_id", "association_id", "context_id", "context_code", "speedgrader_url",
    "html_url", "url",
}


def replace_twin_ids(val, id_map, key=None):
    if isinstance(val, dict):
        return {k: replace_twin_ids(v, id_map, k) for k, v in val.items()}
    if isinstance(val, list):
        return [replace_twin_ids(x, id_map, key) for x in val]
    if key in ID_KEYS:
        if isinstance(val, int) and val in id_map:
            return id_map[val]
        if isinstance(val, str):
            if val.isdigit() and int(val) in id_map:
                return str(id_map[int(val)])
            # Single-pass replacement on URLs / context_code (never double-replace)
            pat = re.compile(r"(?<!\d)(" + "|".join(str(k) for k in sorted(id_map, reverse=True)) + r")(?!\d)")
            return pat.sub(lambda m: str(id_map[int(m.group(1))]), val)
    return val


IDENTITY_ID_KEYS = {"user_id", "author_id", "scorer_id", "assessor_id", "student_id"}


def find_identity_leak(val, forbid_names, forbid_ids, path="$"):
    if isinstance(val, dict):
        for k, v in val.items():
            if k in IDENTITY_ID_KEYS and v is not None:
                try:
                    if int(v) in forbid_ids:
                        return f"{path}.{k}={v!r} leaked forbidden user_id"
                except (ValueError, TypeError):
                    pass
            leak = find_identity_leak(v, forbid_names, forbid_ids, f"{path}.{k}")
            if leak:
                return leak
        return ""
    if isinstance(val, list):
        for i, x in enumerate(val):
            leak = find_identity_leak(x, forbid_names, forbid_ids, f"{path}[{i}]")
            if leak:
                return leak
        return ""
    if isinstance(val, str):
        for name in forbid_names:
            if name and name in val:
                return f"{path} leaked forbidden text {name!r}"
    return ""


def record(name, ok, detail=""):
    global PASS, FAIL
    if ok:
        PASS += 1
        print(f"  PASS  {name}")
    else:
        FAIL += 1
        DIFFS.append((name, detail))
        print(f"  FAIL  {name}: {detail[:300]}")


def first_diff(a, b, path="$"):
    if type(a) != type(b):
        return f"{path}: type {type(a).__name__}({a!r}) != {type(b).__name__}({b!r})"
    if isinstance(a, dict):
        ka, kb = set(a.keys()), set(b.keys())
        if ka != kb:
            return f"{path}: keys only_rails={sorted(ka - kb)} only_rust={sorted(kb - ka)}"
        for k in sorted(ka):
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return ""
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: len rails={len(a)} != rust={len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return ""
    if a != b:
        return f"{path}: rails={a!r} != rust={b!r}"
    return ""


def compare_json(name, method, path_rails, path_rust=None, pseudonym=None, headers=None,
                 body=None, json_body=None, ignore_keys=(), twin_map=None,
                 forbid_substrings=(), forbid_ids=(), expect_status=None, sort_submissions=False):
    path_rust = path_rust or path_rails
    st_r, _, b_r = req(RAILS, method, path_rails, pseudonym=pseudonym, headers=headers, body=body, json_body=json_body)
    st_u, _, b_u = req(RUST, method, path_rust, pseudonym=pseudonym, headers=headers, body=body, json_body=json_body)

    if expect_status is not None and st_u != expect_status:
        record(name, False, f"expected status {expect_status}, got rails={st_r} rust={st_u} | rust={b_u[:140]}")
        return None, None
    if st_r != st_u:
        record(name, False, f"status mismatch rails={st_r} rust={st_u} | rails={b_r[:140]} | rust={b_u[:140]}")
        return b_r, b_u

    if st_r == 204 or (not b_r.strip() and not b_u.strip()):
        record(name, True)
        return b_r, b_u

    try:
        jr = parse_json_loose(b_r)
        ju = parse_json_loose(b_u)
    except Exception as e:
        if b_r == b_u:
            record(name, True)
        else:
            record(name, False, f"non-json diff ({e}): rails={b_r[:120]!r} vs rust={b_u[:120]!r}")
        return b_r, b_u

    # Split forbid_substrings into names vs numeric user_ids for structured leak detection
    f_names = [s for s in forbid_substrings if not str(s).isdigit()]
    f_ids = set(forbid_ids) | {int(s) for s in forbid_substrings if str(s).isdigit()}
    leak = find_identity_leak(ju, f_names, f_ids)
    if leak:
        record(name, False, f"IDENTITY LEAK in Rust response: {leak}")
        return b_r, b_u

    if twin_map:
        ju = replace_twin_ids(ju, twin_map)

    if sort_submissions and isinstance(jr, dict) and isinstance(ju, dict):
        for j in (jr, ju):
            if isinstance(j.get("submissions"), list):
                j["submissions"] = sorted(
                    j["submissions"],
                    key=lambda s: str(s.get("user_id") or s.get("anonymous_id") or s.get("id")),
                )

    nr = norm_json(jr, ignore_keys)
    nu = norm_json(ju, ignore_keys)
    d = first_diff(nr, nu)
    record(name, d == "", d)
    return jr, ju


def extract_env(html):
    m = re.search(r"^\s*ENV\s*=\s*(\{.*\});\s*$", html, re.MULTILINE)
    return json.loads(m.group(1)) if m else None


def extract_content(html):
    m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', html, re.DOTALL)
    return m.group(1) if m else ""


def norm_html_ws(s):
    return re.sub(r"\s+", " ", s).strip()


def compare_html(name, path, pseudonym, forbid_substrings=()):
    st_r, _, b_r = req(RAILS, "GET", path, pseudonym=pseudonym, headers={"Accept": "text/html,application/xhtml+xml"})
    st_u, _, b_u = req(RUST, "GET", path, pseudonym=pseudonym, headers={"Accept": "text/html,application/xhtml+xml"})
    if st_r != st_u:
        record(name, False, f"status mismatch rails={st_r} rust={st_u}")
        return
    for bad in forbid_substrings:
        if bad and bad in b_u:
            record(name, False, f"IDENTITY LEAK in Rust HTML: found {bad!r}")
            return

    env_r = extract_env(b_r)
    env_u = extract_env(b_u)
    if env_r is None or env_u is None:
        record(name, False, f"missing ENV in html (rails={env_r is not None}, rust={env_u is not None})")
        return

    env_diff = first_diff(env_r, env_u, "$ENV")
    if env_diff:
        record(name, False, env_diff)
        return

    for pat, label in [
        (r"<title>(.*?)</title>", "title"),
        (r'<body class="([^"]*)"', "body_class"),
        (r"REMOTES\s*=\s*(.*?);", "REMOTES"),
    ]:
        mr = re.search(pat, b_r)
        mu = re.search(pat, b_u)
        vr = mr.group(1).strip() if mr else None
        vu = mu.group(1).strip() if mu else None
        if vr != vu:
            record(name, False, f"{label}: rails={vr!r} != rust={vu!r}")
            return

    cr = norm_html_ws(extract_content(b_r))
    cu = norm_html_ws(extract_content(b_u))
    if cr != cu:
        i = 0
        while i < min(len(cr), len(cu)) and cr[i] == cu[i]:
            i += 1
        record(name, False, f"#content diff at {i}: rails={cr[max(0,i-40):i+80]!r} vs rust={cu[max(0,i-40):i+80]!r}")
        return

    record(name, True)


def main():
    with open(FIXTURES_PATH) as f:
        fx = json.load(f)

    mode = sys.argv[1] if len(sys.argv) > 1 else "all"
    users = fx["users"]
    uid = lambda role: users[role]["id"]
    ps = lambda role: users[role]["pseudonym"] if role else None

    r = fx["read"]
    cid = r["course_id"]
    a_basic = r["basic"]["id"]
    a_mod = r["mod"]["id"]
    a_anon = r["anon_mod"]["id"]
    a_hidden = r["hidden_mod"]["id"]
    old_ts = "&last_updated_at=2020-01-01T00:00:00Z"

    if mode in ("all", "api"):
        print("=== 1. provisional_grades#status ===")
        for label, role, asg, sid, extra_qs, expect, forbid in [
            ("mod teacher s1", "teacher", a_mod, uid("student1"), "", 200, ()),
            ("mod teacher s1 full (last_updated_at)", "teacher", a_mod, uid("student1"), old_ts, 200, ()),
            ("mod teacher s2 full", "teacher", a_mod, uid("student2"), old_ts, 200, ()),
            ("mod teacher s3 ungraded full", "teacher", a_mod, uid("student3"), old_ts, 200, ()),
            ("mod ta1 s1", "ta1", a_mod, uid("student1"), "", 200, ()),
            ("mod ta1 s1 full refused (non-mod)", "ta1", a_mod, uid("student1"), old_ts, 403, ()),
            ("mod ta2 s1", "ta2", a_mod, uid("student1"), "", 200, ()),
            ("mod admin s1 full", "admin", a_mod, uid("student1"), old_ts, 200, ()),
            ("anon_mod teacher s1 full (hide graders & students)", "teacher", a_anon, uid("student1"), old_ts, 200,
             ("Alice Student", "TA One", "TA Two", str(uid("ta1")), str(uid("ta2")))),
            ("anon_mod ta1 s1 (hide student & ta2)", "ta1", a_anon, uid("student1"), "", 200,
             ("Alice Student", "TA Two", str(uid("ta2")))),
            ("hidden_mod teacher s1 full", "teacher", a_hidden, uid("student1"), old_ts, 200, ()),
            ("hidden_mod ta1 s1", "ta1", a_hidden, uid("student1"), "", 200, ("Secret TA2",)),
            ("mod admin_deny short 200", "admin_deny", a_mod, uid("student1"), "", 200, ()),
            ("mod admin_deny full refused (no select_final_grade)", "admin_deny", a_mod, uid("student1"), old_ts, 403, ()),
            ("mod student1 refused", "student1", a_mod, uid("student1"), "", 403, ()),
            ("mod outsider refused", "outsider", a_mod, uid("student1"), "", 403, ()),
            ("mod unauthenticated", None, a_mod, uid("student1"), "", 401, ()),
            ("mod missing student_id", "teacher", a_mod, None, "", 400, ()),
            ("mod empty student_id 404", "ta1", a_mod, "", "", 404, ()),
            ("basic non-moderated 400", "teacher", a_basic, uid("student1"), "", 400, ()),
        ]:
            qs = f"?student_id={sid}{extra_qs}" if sid is not None else ""
            compare_json(
                f"pg_status {label}",
                "GET",
                f"/api/v1/courses/{cid}/assignments/{asg}/provisional_grades/status{qs}",
                pseudonym=ps(role),
                forbid_substrings=forbid,
                expect_status=expect,
            )

        print("=== 2. anonymous_provisional_grades#status ===")
        anon_s1 = r["anon_mod"]["s1_anon_id"]
        for label, role, asg, aid_param, extra_qs, expect, forbid in [
            ("anon_mod teacher", "teacher", a_anon, anon_s1, "", 200,
             ("Alice Student", str(uid("student1")), "TA One", "TA Two", str(uid("ta1")), str(uid("ta2")))),
            ("anon_mod teacher full (hide students & graders)", "teacher", a_anon, anon_s1, old_ts, 200,
             ("Alice Student", str(uid("student1")), "TA One", "TA Two", str(uid("ta1")), str(uid("ta2")))),
            ("anon_mod ta1", "ta1", a_anon, anon_s1, "", 200,
             ("Alice Student", str(uid("student1")), "TA Two", str(uid("ta2")))),
            ("anon_mod ta1 full refused", "ta1", a_anon, anon_s1, old_ts, 403, ()),
            ("anon_mod admin full", "admin", a_anon, anon_s1, old_ts, 200,
             ("Alice Student", str(uid("student1")))),
            ("anon_mod student1 refused", "student1", a_anon, anon_s1, "", 403, ()),
            ("anon_mod outsider refused", "outsider", a_anon, anon_s1, "", 403, ()),
            ("anon_mod missing anonymous_id", "teacher", a_anon, None, "", 400, ()),
            ("anon_mod empty anonymous_id 404", "ta1", a_anon, "", "", 404, ()),
            ("basic non-moderated 404", "teacher", a_basic, r["mod"]["s1_anon_id"], "", 404, ()),
        ]:
            qs = f"?anonymous_id={aid_param}{extra_qs}" if aid_param is not None else ""
            compare_json(
                f"anon_pg_status {label}",
                "GET",
                f"/api/v1/courses/{cid}/assignments/{asg}/anonymous_provisional_grades/status{qs}",
                pseudonym=ps(role),
                forbid_substrings=forbid,
                expect_status=expect,
            )

        print("=== 3. moderation_set#index ===")
        for label, role, asg, expect in [
            ("mod teacher", "teacher", a_mod, 200),
            ("mod admin", "admin", a_mod, 200),
            ("mod ta1 refused", "ta1", a_mod, 403),
            ("mod admin_deny refused", "admin_deny", a_mod, 403),
            ("mod student1 refused", "student1", a_mod, 403),
            ("mod outsider refused", "outsider", a_mod, 403),
            ("basic non-moderated refused", "teacher", a_basic, 403),
            ("anon_mod teacher", "teacher", a_anon, 200),
        ]:
            compare_json(
                f"mod_set_index {label}",
                "GET",
                f"/api/v1/courses/{cid}/assignments/{asg}/moderated_students",
                pseudonym=ps(role),
                expect_status=expect,
            )

        print("=== 4. gradebooks#speed_grader.json ===")
        for label, role, asg, expect, forbid, use_accept in [
            ("basic teacher (.json)", "teacher", a_basic, 200, (), False),
            ("basic teacher (Accept json)", "teacher", a_basic, 200, (), True),
            ("attachments + turnitin_data teacher", "teacher", r["att"]["id"], 200, (), False),
            ("classic quiz teacher", "teacher", r["quiz"]["id"], 200, (), False),
            ("mod teacher", "teacher", a_mod, 200, (), False),
            ("mod ta1", "ta1", a_mod, 200, (), False),
            ("mod ta3 (slots full)", "ta3", a_mod, 200, (), False),
            ("anon_mod teacher (hide students & graders)", "teacher", a_anon, 200,
             ("Alice Student", "Bob Student", "Cara Student", "TA One", "TA Two",
              str(uid("student1")), str(uid("student2")), str(uid("ta1")), str(uid("ta2"))), False),
            ("anon_mod ta1 (hide students & ta2)", "ta1", a_anon, 200,
             ("Alice Student", "Bob Student", "Cara Student", "TA Two",
              str(uid("student1")), str(uid("student2")), str(uid("ta2"))), False),
            ("hidden_mod ta1 (hide ta2 comment)", "ta1", a_hidden, 200, ("Secret TA2",), False),
            ("hidden_mod ta2 (hide ta1 comment)", "ta2", a_hidden, 200, ("Secret TA1",), False),
            ("basic student1 refused", "student1", a_basic, 403, (), False),
            ("basic outsider refused", "outsider", a_basic, 403, (), False),
        ]:
            p = (
                f"/courses/{cid}/gradebook/speed_grader?assignment_id={asg}"
                if use_accept
                else f"/courses/{cid}/gradebook/speed_grader.json?assignment_id={asg}"
            )
            hdrs = {"Accept": "application/json"} if use_accept else None
            compare_json(
                f"sg_json {label}",
                "GET",
                p,
                pseudonym=ps(role),
                headers=hdrs,
                forbid_substrings=forbid,
                expect_status=expect,
                sort_submissions=True,
            )

        print("=== 5. Write actions on twin courses (write_rails vs write_rust) ===")
        wa = fx["write_rails"]
        wb = fx["write_rust"]
        twin_map = {
            wb["course_id"]: wa["course_id"],
            wb["basic"]["id"]: wa["basic"]["id"],
            wb["basic"]["ra_id"]: wa["basic"]["ra_id"],
            wb["basic"]["rubric_id"]: wa["basic"]["rubric_id"],
            wb["basic"]["s1_id"]: wa["basic"]["s1_id"],
            wb["mod"]["id"]: wa["mod"]["id"],
            wb["mod"]["ra_id"]: wa["mod"]["ra_id"],
            wb["mod"]["s1_id"]: wa["mod"]["s1_id"],
            wb["mod"]["s2_id"]: wa["mod"]["s2_id"],
            wb["mod"]["pg1_id"]: wa["mod"]["pg1_id"],
            wb["mod"]["pg2_id"]: wa["mod"]["pg2_id"],
            wb["mod"]["pg3_id"]: wa["mod"]["pg3_id"],
            wb["mod"]["pg4_id"]: wa["mod"]["pg4_id"],
            wb["anon_mod"]["id"]: wa["anon_mod"]["id"],
            wb["anon_mod"]["s1_id"]: wa["anon_mod"]["s1_id"],
            wb["anon_mod"]["pg1_id"]: wa["anon_mod"]["pg1_id"],
            wb["anon_mod"]["pg2_id"]: wa["anon_mod"]["pg2_id"],
            wb["empty_mod"]["id"]: wa["empty_mod"]["id"],
        }

        # 5a. moderation_set#create
        compare_json(
            "mod_set_create teacher",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/moderated_students",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/moderated_students",
            pseudonym=ps("teacher"),
            json_body={"student_ids": [uid("student1"), uid("student2")]},
            twin_map=twin_map,
            expect_status=200,
        )
        compare_json(
            "mod_set_create ta1 refused",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/moderated_students",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/moderated_students",
            pseudonym=ps("ta1"),
            json_body={"student_ids": [uid("student1")]},
            expect_status=403,
        )

        # 5b. provisional_grades#select
        compare_json(
            "pg_select ta1 refused",
            "PUT",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/{wa['mod']['pg1_id']}/select",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/{wb['mod']['pg1_id']}/select",
            pseudonym=ps("ta1"),
            expect_status=403,
        )
        compare_json(
            "pg_select teacher",
            "PUT",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/{wa['mod']['pg1_id']}/select",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/{wb['mod']['pg1_id']}/select",
            pseudonym=ps("teacher"),
            twin_map={
                wb["mod"]["id"]: wa["mod"]["id"],
                wb["mod"]["pg1_id"]: wa["mod"]["pg1_id"],
            },
            expect_status=200,
        )
        compare_json(
            "pg_select teacher anon_mod (hide student_id)",
            "PUT",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['anon_mod']['id']}/provisional_grades/{wa['anon_mod']['pg1_id']}/select",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['anon_mod']['id']}/provisional_grades/{wb['anon_mod']['pg1_id']}/select",
            pseudonym=ps("teacher"),
            ignore_keys=("anonymous_id",),
            twin_map={
                wb["anon_mod"]["id"]: wa["anon_mod"]["id"],
                wb["anon_mod"]["pg1_id"]: wa["anon_mod"]["pg1_id"],
            },
            forbid_substrings=(str(uid("student1")), "Alice Student"),
            expect_status=200,
        )

        # 5c. provisional_grades#publish (incomplete -> 422, refused -> 403, empty_mod -> 200 in Rust)
        compare_json(
            "pg_publish incomplete 422",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/publish",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/publish",
            pseudonym=ps("teacher"),
            expect_status=422,
        )
        compare_json(
            "pg_publish ta1 refused",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/publish",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/publish",
            pseudonym=ps("ta1"),
            expect_status=403,
        )
        compare_json(
            "pg_publish empty_mod 200",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['empty_mod']['id']}/provisional_grades/publish",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['empty_mod']['id']}/provisional_grades/publish",
            pseudonym=ps("teacher"),
            ignore_keys=("grades_published_at", "updated_at", "lti_context_id", "created_at"),
            twin_map=twin_map,
            expect_status=200,
        )

        # 5d. provisional_grades#bulk_select
        compare_json(
            "pg_bulk_select ta1 refused",
            "PUT",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/bulk_select",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/bulk_select",
            pseudonym=ps("ta1"),
            json_body={"provisional_grade_ids": [wa["mod"]["pg3_id"]]},
            expect_status=403,
        )
        st_r, _, b_r = req(
            RAILS, "PUT",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/bulk_select",
            pseudonym=ps("teacher"),
            json_body={"provisional_grade_ids": [wa["mod"]["pg2_id"], wa["mod"]["pg3_id"]]},
        )
        st_u, _, b_u = req(
            RUST, "PUT",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/bulk_select",
            pseudonym=ps("teacher"),
            json_body={"provisional_grade_ids": [wb["mod"]["pg2_id"], wb["mod"]["pg3_id"]]},
        )
        if st_r == st_u == 200:
            jr = parse_json_loose(b_r)
            ju = replace_twin_ids(parse_json_loose(b_u), twin_map)
            d = first_diff(jr, ju)
            record("pg_bulk_select teacher", d == "", d)
        else:
            record("pg_bulk_select teacher", False, f"rails={st_r} rust={st_u} | rust={b_u[:120]}")

        # 5e. speed_grader_settings
        compare_json(
            "sg_settings unauthenticated refused",
            "POST",
            f"/courses/{wa['course_id']}/gradebook/speed_grader_settings",
            f"/courses/{wb['course_id']}/gradebook/speed_grader_settings",
            pseudonym=None,
            body="selected_section_id=all",
            headers={"Accept": "application/json"},
            expect_status=401,
        )
        compare_json(
            "sg_settings teacher grade_by_question",
            "POST",
            f"/courses/{wa['course_id']}/gradebook/speed_grader_settings",
            f"/courses/{wb['course_id']}/gradebook/speed_grader_settings",
            pseudonym=ps("teacher"),
            body="enable_speedgrader_grade_by_question=1",
            expect_status=200,
        )
        compare_json(
            "sg_settings teacher section_id",
            "POST",
            f"/courses/{wa['course_id']}/gradebook/speed_grader_settings",
            f"/courses/{wb['course_id']}/gradebook/speed_grader_settings",
            pseudonym=ps("teacher"),
            body="selected_section_id=all",
            expect_status=200,
        )

        # 5f. rubric_assessments#create
        ra_form = urllib.parse.urlencode({
            "rubric_assessment[user_id]": str(uid("student1")),
            "rubric_assessment[assessment_type]": "grading",
            "rubric_assessment[criterion_crit_1][points]": "10",
            "rubric_assessment[criterion_crit_1][rating_id]": "rat_1",
            "rubric_assessment[criterion_crit_1][comments]": "Great essay",
        })
        compare_json(
            "rubric_assessments#create basic teacher",
            "POST",
            f"/courses/{wa['course_id']}/rubric_associations/{wa['basic']['ra_id']}/assessments",
            f"/courses/{wb['course_id']}/rubric_associations/{wb['basic']['ra_id']}/assessments",
            pseudonym=ps("teacher"),
            body=ra_form,
            headers={"Accept": "application/json"},
            ignore_keys=(
                "id", "created_at", "updated_at", "graded_at", "submitted_at", "posted_at",
                "last_comment_at", "artifact_id", "lti_context_id", "lti_id", "rubric_id", "anonymous_id",
            ),
            twin_map=twin_map,
            expect_status=200,
        )
        ra_prov_form = urllib.parse.urlencode({
            "provisional": "true",
            "rubric_assessment[user_id]": str(uid("student2")),
            "rubric_assessment[assessment_type]": "grading",
            "rubric_assessment[criterion_mcrit_1][points]": "19",
            "rubric_assessment[criterion_mcrit_1][comments]": "Provisional rubric note",
        })
        compare_json(
            "rubric_assessments#create provisional ta2",
            "POST",
            f"/courses/{wa['course_id']}/rubric_associations/{wa['mod']['ra_id']}/assessments",
            f"/courses/{wb['course_id']}/rubric_associations/{wb['mod']['ra_id']}/assessments",
            pseudonym=ps("ta2"),
            body=ra_prov_form,
            headers={"Accept": "application/json"},
            ignore_keys=(
                "id", "created_at", "updated_at", "graded_at", "submitted_at", "posted_at",
                "last_comment_at", "artifact_id", "provisional_grade_id", "lti_context_id",
                "lti_id", "rubric_id", "anonymous_id",
            ),
            twin_map=twin_map,
            expect_status=200,
        )
        compare_json(
            "rubric_assessments#create student1 refused",
            "POST",
            f"/courses/{wa['course_id']}/rubric_associations/{wa['basic']['ra_id']}/assessments",
            f"/courses/{wb['course_id']}/rubric_associations/{wb['basic']['ra_id']}/assessments",
            pseudonym=ps("student1"),
            body=ra_form,
            headers={"Accept": "application/json"},
            expect_status=403,
        )

        # 5g. provisional_grades#publish (complete with graded subs -> fallback to Rails due to late_policy)
        compare_json(
            "pg_publish teacher complete",
            "POST",
            f"/api/v1/courses/{wa['course_id']}/assignments/{wa['mod']['id']}/provisional_grades/publish",
            f"/api/v1/courses/{wb['course_id']}/assignments/{wb['mod']['id']}/provisional_grades/publish",
            pseudonym=ps("teacher"),
            ignore_keys=("grades_published_at", "updated_at", "lti_context_id", "created_at"),
            twin_map=twin_map,
            expect_status=200,
        )

        # 5h. NoLP suite: POST _method=put select, Rust provisional_grades#publish, Rust use_for_grading rubric
        na = fx["nolp_rails"]
        nb = fx["nolp_rust"]
        nolp_map = {
            nb["course_id"]: na["course_id"],
            nb["mod_id"]: na["mod_id"],
            nb["pg1_id"]: na["pg1_id"],
            nb["pg2_id"]: na["pg2_id"],
            nb["ufg_asg_id"]: na["ufg_asg_id"],
            nb["ufg_s1_id"]: na["ufg_s1_id"],
            nb["ufg_ra_id"]: na["ufg_ra_id"],
            nb["ufg_rubric_id"]: na["ufg_rubric_id"],
        }
        compare_json(
            "nolp pg_select POST _method=put",
            "POST",
            f"/api/v1/courses/{na['course_id']}/assignments/{na['mod_id']}/provisional_grades/{na['pg2_id']}/select",
            f"/api/v1/courses/{nb['course_id']}/assignments/{nb['mod_id']}/provisional_grades/{nb['pg2_id']}/select",
            pseudonym=ps("teacher"),
            body="_method=put",
            twin_map=nolp_map,
            expect_status=200,
        )
        compare_json(
            "nolp pg_publish teacher complete (in Rust)",
            "POST",
            f"/api/v1/courses/{na['course_id']}/assignments/{na['mod_id']}/provisional_grades/publish",
            f"/api/v1/courses/{nb['course_id']}/assignments/{nb['mod_id']}/provisional_grades/publish",
            pseudonym=ps("teacher"),
            ignore_keys=("grades_published_at", "updated_at", "lti_context_id", "created_at", "assignment_group_id"),
            twin_map=nolp_map,
            expect_status=200,
        )
        ufg_form = urllib.parse.urlencode({
            "rubric_assessment[user_id]": str(uid("student1")),
            "rubric_assessment[assessment_type]": "grading",
            "rubric_assessment[criterion_uc_1][points]": "10",
            "rubric_assessment[criterion_uc_1][rating_id]": "ur_1",
            "rubric_assessment[criterion_uc_1][comments]": "Awesome",
        })
        compare_json(
            "nolp rubric_assessments#create use_for_grading (in Rust)",
            "POST",
            f"/courses/{na['course_id']}/rubric_associations/{na['ufg_ra_id']}/assessments",
            f"/courses/{nb['course_id']}/rubric_associations/{nb['ufg_ra_id']}/assessments",
            pseudonym=ps("teacher"),
            body=ufg_form,
            headers={"Accept": "application/json"},
            ignore_keys=(
                "id", "created_at", "updated_at", "graded_at", "submitted_at", "posted_at",
                "last_comment_at", "artifact_id", "lti_context_id", "lti_id", "rubric_id", "anonymous_id",
            ),
            twin_map=nolp_map,
            expect_status=200,
        )

    if mode in ("all", "html"):
        print("=== 6. gradebooks#speed_grader HTML ===")
        for label, role, asg, forbid in [
            ("basic teacher", "teacher", a_basic, ()),
            ("mod teacher", "teacher", a_mod, ()),
            ("mod ta1", "ta1", a_mod, ()),
            ("anon_mod teacher", "teacher", a_anon,
             ("Alice Student", "Bob Student", "TA One", "TA Two")),
            ("anon_mod ta1", "ta1", a_anon,
             ("Alice Student", "Bob Student", "TA Two")),
        ]:
            compare_html(
                f"sg_html {label}",
                f"/courses/{cid}/gradebook/speed_grader?assignment_id={asg}",
                pseudonym=ps(role),
                forbid_substrings=forbid,
            )
        na = fx["nolp_rails"]
        compare_html(
            "sg_html enhanced_rubrics outcome_data teacher",
            f"/courses/{na['course_id']}/gradebook/speed_grader?assignment_id={na['er_asg_id']}",
            pseudonym=ps("teacher"),
        )

    print(f"\nSUMMARY: {PASS} passed, {FAIL} failed (total {PASS + FAIL})")
    if DIFFS:
        print("\nFAILURES:")
        for n, d in DIFFS:
            print(f"  - {n}: {d}")
        sys.exit(1)


if __name__ == "__main__":
    main()
