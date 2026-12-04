"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
from dataclasses import dataclass, field

@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    headers: dict = field(default_factory=dict)
    form: object = None
    write: bool = False
    rows: object = None
    raw_body: object = None

JSON_H = {"Accept": "application/json"}
XHR_H = {"Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest"}

def gc(s):
    """Group category validations, and categories whose context is unset or gone."""
    out = []
    for key in ["noctx", "gone"]:
        cid = s[key]
        for who in ["teacher", None]:
            out += [
                Case(f"{key} show {who}", f"/api/v1/group_categories/{cid}", who, "GET", JSON_H),
                Case(f"{key} groups {who}", f"/api/v1/group_categories/{cid}/groups", who, "GET", JSON_H),
                Case(f"{key} users {who}", f"/api/v1/group_categories/{cid}/users", who, "GET", JSON_H),
                Case(f"{key} export {who}", f"/api/v1/group_categories/{cid}/export", who, "GET", JSON_H),
                Case(f"{key} update {who}", f"/api/v1/group_categories/{cid}", who, "PUT", JSON_H, {"name": "X"}, True),
                Case(f"{key} destroy {who}", f"/api/v1/group_categories/{cid}", who, "DELETE", JSON_H, None, True),
                Case(f"{key} assign {who}", f"/api/v1/group_categories/{cid}/assign_unassigned_members", who, "POST", JSON_H, {"sync": "true"}, True),
                Case(f"{key} group create {who}", f"/api/v1/group_categories/{cid}/groups", who, "POST", JSON_H, {"name": "G"}, True),
                Case(f"{key} import {who}", f"/api/v1/group_categories/{cid}/import", who, "POST", JSON_H, {"attachment": "x"}, True),
                Case(f"{key} web update {who}", f"/group_categories/{cid}", who, "PUT", XHR_H, {"category[name]": "X"}, True),
                Case(f"{key} clone {who}", f"/group_categories/{cid}/clone_with_name", who, "POST", XHR_H, {"name": "Copy"}, True),
            ]
    c1, c2 = s["c1"], s["c2"]
    create = [
        ("blank name", c1, {"name": ""}),
        ("no name", c1, {}),
        ("reserved", c1, {"name": "Student Groups"}),
        ("imported", c1, {"name": "Imported Groups"}),
        ("duplicate", c1, {"name": "Set A"}),
        ("long", c1, {"name": "n" * 256}),
        ("long with count", c1, {"name": "n" * 253, "create_group_count": "12", "split_group_count": "12"}),
        ("group_limit 1", c1, {"name": "Lim", "group_limit": "1"}),
        ("group_limit abc", c1, {"name": "Lim", "group_limit": "abc"}),
        ("blank and limit", c1, {"name": " ", "group_limit": "0"}),
        ("tag limit", c2, {"name": "One More", "non_collaborative": "true"}),
        ("tag limit blank", c2, {"name": "", "non_collaborative": "true", "group_limit": "1"}),
        ("non_collab long", c1, {"name": "n" * 256, "non_collaborative": "true"}),
        ("non_collab reserved ok", c1, {"name": "Student Groups", "non_collaborative": "true"}),
        ("ok", c1, {"name": "Fresh"}),
    ]
    for name, course, form in create:
        out.append(Case(f"create {name}", f"/api/v1/courses/{course}/group_categories", "teacher", "POST", JSON_H, form, True))
    out.append(Case("create blank student", f"/api/v1/courses/{c1}/group_categories", "stu", "POST", JSON_H, {"name": ""}, True))
    out.append(Case("create blank logged out", f"/api/v1/courses/{c1}/group_categories", None, "POST", JSON_H, {"name": ""}, True))
    root = s["root"]
    for name, form in [("acct self_signup", {"name": "S", "self_signup": "enabled"}),
                       ("acct communities", {"name": "Communities"}),
                       ("acct self_signup blank", {"name": "", "enable_self_signup": "1", "group_limit": "1"}),
                       ("acct student groups ok", {"name": "Student Groups"})]:
        out.append(Case(f"create {name}", f"/api/v1/accounts/{root}/group_categories", "admin", "POST", JSON_H, form, True))
    for name, form in [("blank", {"category[name]": ""}), ("dup", {"category[name]": "Set B", "category[group_limit]": "1"})]:
        out.append(Case(f"web create {name} xhr", f"/courses/{c1}/group_categories", "teacher", "POST", XHR_H, form, True))
        out.append(Case(f"web create {name} json", f"/courses/{c1}/group_categories.json", "teacher", "POST", JSON_H, form, True))
    update = [
        ("blank", "set_a", {"name": ""}),
        ("dup", "set_a", {"name": "Set B"}),
        ("reserved", "set_a", {"name": "Student Groups"}),
        ("same", "set_a", {"name": "Set A"}),
        ("long", "set_a", {"name": "n" * 256}),
        ("limit 1", "set_b", {"group_limit": "1"}),
        ("limit 1 and dup", "set_b", {"name": "Set A", "group_limit": "1"}),
        ("low unchanged", "low", {"name": "Low Limit"}),
        ("low raised", "low", {"group_limit": "4"}),
        ("acct self_signup", "acct_cat", {"self_signup": "enabled"}),
        ("acct dup self_signup", "acct_cat", {"name": "Acct Set", "self_signup": "enabled", "group_limit": "1"}),
        ("non_collab blank", "nc", {"name": ""}),
    ]
    for name, key, form in update:
        who = "admin" if key == "acct_cat" else "teacher"
        out.append(Case(f"update {name}", f"/api/v1/group_categories/{s[key]}", who, "PUT", JSON_H, form, True))
        out.append(Case(f"web update {name}", f"/group_categories/{s[key]}", who, "PUT", XHR_H,
                        {f"category[{k}]": v for k, v in form.items()}, True))
    out.append(Case("update blank student", f"/api/v1/group_categories/{s['set_a']}", "stu", "PUT", JSON_H, {"name": ""}, True))
    for name, key, n in [("blank", "set_a", ""), ("dup", "set_a", "Set B"), ("reserved", "set_a", "Imported Groups"),
                         ("low", "low", "Low Copy"), ("tags full", "tags", "Full Copy"), ("ok", "set_a", "Copy A")]:
        out.append(Case(f"clone {name}", f"/group_categories/{s[key]}/clone_with_name", "teacher", "POST", XHR_H, {"name": n}, True))
    out.append(Case("clone blank student", f"/group_categories/{s['set_a']}/clone_with_name", "stu", "POST", XHR_H, {"name": ""}, True))
    return out

SETS = {"gc": gc}

def gp_form(rows):
    form = []
    for r in rows:
        for k, v in r.items():
            form.append((f"grading_periods[][{k}]", v))
    return form

def gp(s):
    """Grading period validations: single update (course) and batch update (account set)."""
    out = []
    c1, cp1, cp2 = s["c1"], s["cp1"], s["cp2"]
    single = [
        ("blank title", {"title": ""}),
        ("blank start", {"start_date": ""}),
        ("blank end", {"end_date": ""}),
        ("all blank", {"title": " ", "start_date": "", "end_date": ""}),
        ("end before start", {"end_date": "2025-12-01T00:00:00Z"}),
        ("overlap", {"end_date": "2026-04-01T00:00:00Z"}),
        ("overlap same minute ok", {"end_date": "2026-03-01T00:00:30Z"}),
        ("end before start and title", {"title": "", "end_date": "2025-12-01T00:00:00Z"}),
        ("ok", {"title": "Renamed"}),
    ]
    for name, form in single:
        path = f"/api/v1/courses/{c1}/grading_periods/{cp1}"
        out.append(Case(f"course update {name}", path, "teacher", "PUT", JSON_H, gp_form([form]), True))
    out.append(Case("course update blank outsider", f"/api/v1/courses/{c1}/grading_periods/{cp1}", "out", "PUT", JSON_H,
                    gp_form([{"title": ""}]), True))
    out.append(Case("course update blank logged out", f"/api/v1/courses/{c1}/grading_periods/{cp1}", None, "PUT", JSON_H,
                    gp_form([{"title": ""}]), True))
    ap1, ap2 = s["ap1"], s["ap2"]
    T = lambda m, d=1: f"2026-{m:02d}-{d:02d}T00:00:00Z"
    batch = [
        ("new blank", [{"title": "", "start_date": T(7), "end_date": T(8)}]),
        ("new no dates", [{"title": "N"}]),
        ("new end before start", [{"title": "N", "start_date": T(8), "end_date": T(7)}]),
        ("new close before end", [{"title": "N", "start_date": T(7), "end_date": T(8), "close_date": T(7, 20)}]),
        ("new overlaps existing", [{"title": "N", "start_date": T(5), "end_date": T(8)}]),
        ("existing blank", [{"id": str(ap1), "title": ""}]),
        ("existing null title", [{"id": str(ap1), "title": None}]),
        ("existing end before start", [{"id": str(ap1), "end_date": "2025-12-01T00:00:00Z"}]),
        ("existing end blank", [{"id": str(ap1), "end_date": ""}]),
        ("pair overlap", [{"id": str(ap1), "end_date": T(4)}, {"id": str(ap2)}]),
        ("pair overlap and blank", [{"id": str(ap1), "end_date": T(4)}, {"id": str(ap2), "title": ""}]),
        ("pair blank only", [{"id": str(ap1), "title": ""}, {"id": str(ap2)}]),
        ("three with new", [{"id": str(ap1)}, {"id": str(ap2), "start_date": T(2)}, {"title": "", "start_date": T(1, 15), "end_date": T(9)}]),
        ("pair missing date", [{"id": str(ap1)}, {"title": "N", "end_date": T(9)}]),
        ("ok", [{"id": str(ap1), "title": "T1b"}, {"title": "T3", "start_date": T(6), "end_date": T(9)}]),
    ]
    for name, rows in batch:
        form = []
        for r in rows:
            for k, v in r.items():
                form.append((f"grading_periods[][{k}]", "" if v is None else v))
        path = f"/api/v1/grading_period_sets/{s['ag']}/grading_periods/batch_update"
        if name == "existing null title":
            out.append(Case(f"batch {name}", path, "admin", "PATCH", {**JSON_H, "Content-Type": "application/json"}, None, True,
                            raw_body=__import__("json").dumps({"grading_periods": [{"id": str(ap1), "title": None}]})))
            continue
        out.append(Case(f"batch {name}", path, "admin", "PATCH", JSON_H, form, True))
    out.append(Case("batch blank teacher", f"/api/v1/grading_period_sets/{s['ag']}/grading_periods/batch_update", "teacher",
                    "PATCH", JSON_H, gp_form([{"id": str(ap1), "title": ""}]), True))
    return out

SETS["gp"] = gp

def cl(s):
    """Course update `course[locale]`: `validates_locale`."""
    out = []
    for key in ["c1", "c_fr"]:
        cid = s[key]
        for loc in ["fr", "de", "en", "", "xx", "zh-CN", "zh-Hant", "fr-CA"]:
            out.append(Case(f"api {key} locale={loc!r}", f"/api/v1/courses/{cid}", "teacher", "PUT", JSON_H,
                            {"course[locale]": loc}, True))
        out.append(Case(f"api {key} bad locale and long name", f"/api/v1/courses/{cid}", "teacher", "PUT", JSON_H,
                        {"course[locale]": "xx", "course[name]": "n" * 300}, True))
        out.append(Case(f"api {key} locale fr and name", f"/api/v1/courses/{cid}", "teacher", "PUT", JSON_H,
                        {"course[locale]": "fr", "course[name]": "Renamed"}, True))
        for loc in ["de", "xx"]:
            out.append(Case(f"web json {key} locale={loc}", f"/courses/{cid}", "teacher", "PUT", JSON_H,
                            {"course[locale]": loc}, True))
            out.append(Case(f"web html {key} locale={loc}", f"/courses/{cid}", "teacher", "PUT", {"Accept": "text/html"},
                            {"course[locale]": loc}, True))
    out.append(Case("api student locale", f"/api/v1/courses/{s['c1']}", "stu", "PUT", JSON_H, {"course[locale]": "xx"}, True))
    out.append(Case("api logged out locale", f"/api/v1/courses/{s['c1']}", None, "PUT", JSON_H, {"course[locale]": "de"}, True))
    return out

SETS["cl"] = cl

def asis(s):
    """Assignment API `sis_assignment_id` and `integration_id`, with and without manage_sis."""
    out = []
    c1 = s["c1"]
    vals = [
        ("sis new", {"assignment[sis_assignment_id]": "NEW-SIS"}),
        ("sis blank", {"assignment[sis_assignment_id]": ""}),
        ("sis taken", {"assignment[sis_assignment_id]": "TAKEN"}),
        ("sis same", {"assignment[sis_assignment_id]": "A1-SIS"}),
        ("integration", {"assignment[integration_id]": "INT-9"}),
        ("integration blank", {"assignment[integration_id]": ""}),
        ("both", {"assignment[sis_assignment_id]": "S2", "assignment[integration_id]": "I2"}),
    ]
    for who in ["admin", "teacher"]:
        for name, form in vals:
            f = {"assignment[name]": "Created", **form}
            out.append(Case(f"create {name} {who}", f"/api/v1/courses/{c1}/assignments", who, "POST", JSON_H, f, True))
            for a in ["a1", "a2"]:
                out.append(Case(f"update {a} {name} {who}", f"/api/v1/courses/{c1}/assignments/{s[a]}", who, "PUT",
                                JSON_H, form, True))
    out.append(Case("update sis student", f"/api/v1/courses/{c1}/assignments/{s['a2']}", "stu", "PUT", JSON_H,
                    {"assignment[sis_assignment_id]": "X"}, True))
    out.append(Case("create sis logged out", f"/api/v1/courses/{c1}/assignments", None, "POST", JSON_H,
                    {"assignment[name]": "X", "assignment[sis_assignment_id]": "X"}, True))
    return out

SETS["asis"] = asis

def qp(s):
    """assignments#publish_quizzes / unpublish_quizzes refusals as HTML (seed_as)."""
    out = []
    c1 = s["c1"]
    H = {"Accept": "text/html"}
    for verb in ["publish", "unpublish"]:
        path = f"/courses/{c1}/assignments/{verb}/quiz"
        form = [("quizzes[]", str(s["a2"]))]
        out.append(Case(f"{verb} logged out html", path, None, "POST", H, form, True))
        out.append(Case(f"{verb} student html", path, "stu", "POST", H, form, True))
        out.append(Case(f"{verb} logged out json", path, None, "POST", JSON_H, form, True))
        out.append(Case(f"{verb} student json", path, "stu", "POST", JSON_H, form, True))
        out.append(Case(f"{verb} missing course html", f"/courses/999999/assignments/{verb}/quiz", None, "POST", H, form, True))
    return out

SETS["qp"] = qp

def br(s):
    """api_user_content's mobile brand overrides for token (not in-app) requests (seed_br)."""
    out = []
    tok = {**JSON_H, "Authorization": f"Bearer {s['token']}"}
    for key in ["c1", "c2"]:
        for who, h, label in [(None, tok, "token"), ("teacher", JSON_H, "session")]:
            out.append(Case(f"event {key} {label}", f"/api/v1/calendar_events/{s[key + '_ev']}", who, "GET", h))
            out.append(Case(f"plain event {key} {label}", f"/api/v1/calendar_events/{s[key + '_plain']}", who, "GET", h))
            out.append(Case(f"quiz {key} {label}", f"/api/v1/courses/{s[key]}/quizzes/{s[key + '_q']}", who, "GET", h))
    return out

SETS["br"] = br

def ep(s):
    """eportfolio pages with attachment sections (seed_ep)."""
    out = []
    H = {"Accept": "text/html"}
    for who in ["owner", "other", None]:
        out.append(Case(f"show {who}", f"/eportfolios/{s['ep']}", who, "GET", H))
        out.append(Case(f"page {who}", f"/eportfolios/{s['ep']}/{s['cat_slug']}/{s['entry_slug']}", who, "GET", H))
        out.append(Case(f"gone page {who}", f"/eportfolios/{s['ep']}/{s['cat_slug']}/{s['gone_slug']}", who, "GET", H))
        out.append(Case(f"entry {who}", f"/eportfolios/{s['ep']}/entries/{s['entry']}", who, "GET", H))
    return out

SETS["ep"] = ep
