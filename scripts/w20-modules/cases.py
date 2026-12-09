"""Gate 1 cases for w20-modules. Each request runs on both servers; write
cases get a full DB diff before/after each side."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    follow: bool = False


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
XHR = {"X-Requested-With": "XMLHttpRequest"}


def pacing(s):
    crs, draft = s["course"], s["draft"]
    sec_a, sec_b, draft_sec = s["sec_a"], s["sec_b"], s["draft_sec"]
    sp = f"/api/v1/courses/{crs}/sections/{sec_b}/pace"
    c = []
    # proxied in cp19: section pace update params Rails casts or drops
    for label, pace in [
        ("exclude_weekends foobar", {"exclude_weekends": "foobar"}),
        ("exclude_weekends no", {"exclude_weekends": "no"}),
        ("exclude_weekends False", {"exclude_weekends": "False"}),
        ("exclude_weekends off", {"exclude_weekends": "off"}),
        ("exclude_weekends blank", {"exclude_weekends": ""}),
        ("exclude_weekends null", {"exclude_weekends": None}),
        ("exclude_weekends list", {"exclude_weekends": ["1"]}),
        ("hard_end_dates 1", {"hard_end_dates": "1"}),
        ("selected_days_to_skip scalar", {"selected_days_to_skip": "foobar"}),
        ("selected_days_to_skip list of hash", {"selected_days_to_skip": [{"a": "b"}]}),
        ("selected_days_to_skip bools", {"selected_days_to_skip": [True, "fri"]}),
    ]:
        c.append(Case(f"section pace update {label}", sp, "teacher", method="PATCH", json_body={"pace": pace}, write=True))
    c.append(Case("section pace update form foobar", sp, "teacher", method="PATCH",
                  form={"pace[exclude_weekends]": "foobar", "pace[selected_days_to_skip]": "foobar"}, write=True))
    for label, pace in [("scalar", "x"), ("list", ["x"]), ("number", 5)]:
        c.append(Case(f"section pace update {label} pace", sp, "teacher", method="PATCH", json_body={"pace": pace}, write=True))
    c.append(Case("draft section pace create list workflow_state", f"/api/v1/courses/{draft}/sections/{draft_sec}/paces",
                  "teacher", method="POST", json_body={"workflow_state": ["unpublished"]}, write=True))
    # no progress: `nil.queued?`
    c.append(Case("section pace show without progress", sp, "teacher"))
    # draft flag on, unpublished create: the pace is written, then `nil.queued?`
    dp = f"/api/v1/courses/{draft}/sections/{draft_sec}/paces"
    c.append(Case("draft section pace create unpublished", dp, "teacher", method="POST",
                  json_body={"workflow_state": "unpublished"}, write=True))
    c.append(Case("draft section pace create published", dp, "teacher", method="POST", json_body={}, write=True))
    # course_paces#create with a blank boolean: NOT NULL
    cp = f"/api/v1/courses/{crs}/course_pacing"
    c.append(Case("course pace create blank exclude_weekends", cp, "teacher", method="POST",
                  json_body={"course_pace": {"course_section_id": sec_a, "exclude_weekends": ""}}, write=True))
    c.append(Case("course pace create exclude_weekends no", cp, "teacher", method="POST",
                  json_body={"course_pace": {"course_section_id": sec_a, "exclude_weekends": "no", "selected_days_to_skip": "x"}}, write=True))
    c.append(Case("course pace update hard_end_dates blank", f"{cp}/{s['primary']}", "teacher", method="PUT",
                  json_body={"course_pace": {"hard_end_dates": ""}}, write=True))
    c.append(Case("compress dates exclude_weekends blank", f"{cp}/compress_dates", "teacher", method="POST",
                  json_body={"course_pace": {"exclude_weekends": "", "course_pace_module_items_attributes": []}}))
    # publish (unregistered before)
    for who in ("teacher", "s1", None):
        c.append(Case(f"publish primary {who}", f"{cp}/{s['primary']}/publish", who, method="POST", json_body={}, write=True))
    c.append(Case("publish missing", f"{cp}/999999/publish", "teacher", method="POST", json_body={}, write=True))
    c.append(Case("publish other course", f"/api/v1/courses/{draft}/course_pacing/{s['primary']}/publish", "teacher",
                  method="POST", json_body={}, write=True))
    # bulk create enrollment paces (unregistered before)
    bc = f"{cp}/bulk_create_enrollment_paces"
    c.append(Case("bulk create json", bc, "teacher", method="POST", write=True, json_body={
        "enrollment_ids": [1, 2], "course_pace": {
            "user_id": 5, "exclude_weekends": False, "end_date": "2026-06-01", "junk": "x",
            "course_pace_module_items_attributes": [{"module_item_id": 1, "duration": 3, "id": 9}, "x"],
            "selected_days_to_skip": ["sat"], "assignments_weighting": {"a": 1, "b": [1, {"c": "d"}]}}}))
    c.append(Case("bulk create form", bc, "teacher", method="POST", write=True, form={
        "enrollment_ids[]": ["3", "4"], "course_pace[hard_end_dates]": "true",
        "course_pace[course_pace_module_items_attributes][0][module_item_id]": "7",
        "course_pace[course_pace_module_items_attributes][0][duration]": "1",
        "course_pace[selected_days_to_skip]": "sun"}))
    c.append(Case("bulk create no course_pace", bc, "teacher", method="POST", write=True, json_body={"enrollment_ids": [1]}))
    c.append(Case("bulk create scalar course_pace", bc, "teacher", method="POST", write=True, json_body={"course_pace": "x"}))
    c.append(Case("bulk create student", bc, "s1", method="POST", write=True, json_body={"course_pace": {"user_id": 1}}))
    c.append(Case("bulk create logged out", bc, None, method="POST", write=True, json_body={"course_pace": {"user_id": 1}}))
    c.append(Case("bulk create get", bc, "teacher"))
    # `load_context`: an enrollment_id or course_section_id param names the context
    pr, spc = s["primary"], s["sec_pace"]
    for q, label in [(f"enrollment_id={s['s1_enr']}", "enrollment"), ("enrollment_id=999999", "missing enrollment"),
                     (f"course_section_id={sec_b}", "section"), (f"course_section_id={sec_a}", "other section"),
                     ("course_section_id=abc", "bad section"), (f"enrollment_id={s['draft_teacher_enr']}", "draft enrollment")]:
        c.append(Case(f"show primary ctx {label}", f"{cp}/{pr}?{q}", "teacher"))
        c.append(Case(f"show section pace ctx {label}", f"{cp}/{spc}?{q}", "teacher"))
        c.append(Case(f"publish section pace ctx {label}", f"{cp}/{spc}/publish?{q}", "teacher", method="POST",
                      json_body={}, write=True))
        c.append(Case(f"update section pace ctx {label}", f"{cp}/{spc}?{q}", "teacher", method="PUT",
                      json_body={"course_pace": {"hard_end_dates": True}}, write=True))
        c.append(Case(f"destroy section pace ctx {label}", f"{cp}/{spc}?{q}", "teacher", method="DELETE", write=True))
        c.append(Case(f"compress ctx {label}", f"{cp}/compress_dates?{q}", "teacher", method="POST",
                      json_body={"course_pace": {"course_pace_module_items_attributes": []}}))
        c.append(Case(f"create ctx {label}", f"{cp}?{q}", "teacher", method="POST",
                      json_body={"course_pace": {"user_id": s["s2"]}}, write=True))
        c.append(Case(f"bulk create ctx {label}", f"{bc}?{q}", "teacher", method="POST", write=True,
                      json_body={"enrollment_ids": [1], "course_pace": {"user_id": 1}}))
    # blackout_dates#bulk_update: one transaction, validations raise
    bdp = f"/api/v1/courses/{crs}/blackout_dates"
    b1, b2 = s["bd1"], s["bd2"]
    for label, body in [
        ("same", [{"id": b1, "start_date": "2026-04-10", "end_date": "2026-04-12", "event_title": "Break"},
                  {"id": str(b2), "start_date": "2026-05-01", "end_date": "2026-05-01", "event_title": "Day off"}]),
        ("partial update", [{"id": b1, "event_title": "Renamed"}, {"id": b2}]),
        ("create and delete", [{"id": b1}, {"start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": "New"}]),
        ("blank id", [{"id": "", "start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": "x"}, {"id": b2}]),
        ("missing title", [{"start_date": "2026-06-01", "end_date": "2026-06-02"}]),
        ("blank title", [{"start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": "  "}]),
        ("long title", [{"start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": "x" * 256}]),
        ("end before start", [{"start_date": "2026-06-03", "end_date": "2026-06-02", "event_title": "x"}]),
        ("bad start", [{"start_date": "nope", "end_date": "2026-06-02", "event_title": "x"}]),
        ("no dates", [{"event_title": "x"}]),
        ("update invalid", [{"id": b1, "end_date": "2026-01-01"}]),
        ("missing id", [{"id": 999999, "event_title": "x"}]),
        ("bad id", [{"id": "abc"}]),
        ("bool title", [{"start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": True}]),
        ("list dates", [{"id": b1, "start_date": ["2026-06-01"]}]),
        ("empty", []),
    ]:
        c.append(Case(f"blackout bulk {label}", bdp, "teacher", method="PUT", json_body={"blackout_dates": body}, write=True))
    for label, body in [("scalar", "x"), ("list", ["x"]),
                        ("odd shapes", {"start_date": "2026-06-01", "end_date": ["x"], "event_title": True}),
                        ("number dates", {"start_date": 5, "end_date": "2026-06-02", "event_title": "n"}),
                        ("ok", {"start_date": "2026-06-01", "end_date": "2026-06-02", "event_title": 7})]:
        c.append(Case(f"blackout create {label}", bdp, "teacher", method="POST", json_body={"blackout_date": body}, write=True))
    c.append(Case("blackout update nil start", f"{bdp}/{b1}", "teacher", method="PUT",
                  json_body={"blackout_date": {"start_date": None}}, write=True))
    c.append(Case("blackout update list title", f"{bdp}/{b1}", "teacher", method="PUT",
                  json_body={"blackout_date": {"event_title": ["x"], "end_date": "2026-04-13"}}, write=True))
    c.append(Case("blackout bulk student", bdp, "s1", method="PUT", json_body={"blackout_dates": []}, write=True))
    # `load_and_run_progress` on a queued progress without its job
    for k in ("nojob_pace", "gone_pace"):
        c.append(Case(f"show {k}", f"{cp}/{s[k]}", "teacher", write=True))
    # a course zone past UTC, and a teacher in Denver
    zc = s["zcourse"]
    zp = f"/api/v1/courses/{zc}/course_pacing"
    items = [{"module_item_id": t, "duration": 2} for t in s["ztags"]]
    for who in ("teacher", "zteacher"):
        c.append(Case(f"zone show primary {who}", f"{zp}/{s['zprimary']}", who))
        c.append(Case(f"zone show section pace {who}", f"{zp}/{s['zsec_pace']}", who))
        c.append(Case(f"zone section pace route {who}", f"/api/v1/courses/{zc}/sections/{s['zsec']}/pace", who))
        c.append(Case(f"zone compress {who}", f"{zp}/compress_dates", who, method="POST",
                      json_body={"course_pace": {"course_pace_module_items_attributes": items}}))
        c.append(Case(f"zone compress section {who}", f"{zp}/compress_dates", who, method="POST",
                      json_body={"course_pace": {"course_section_id": s["zsec"], "course_pace_module_items_attributes": items}}))
        c.append(Case(f"zone compress start {who}", f"{zp}/compress_dates", who, method="POST",
                      json_body={"course_pace": {"start_date": "2026-04-03", "end_date": "2026-04-03",
                                                 "course_pace_module_items_attributes": items}}))
        c.append(Case(f"zone compress end before {who}", f"{zp}/compress_dates", who, method="POST",
                      json_body={"course_pace": {"end_date": "2026-03-02", "course_pace_module_items_attributes": items}}))
    c.append(Case("zone update primary", f"{zp}/{s['zprimary']}", "zteacher", method="PUT",
                  json_body={"course_pace": {"exclude_weekends": False}}, write=True))
    c.append(Case("zone create", zp, "teacher", method="POST",
                  json_body={"course_pace": {"course_section_id": s["zsec"], "course_pace_module_items_attributes": items}}, write=True))
    c.append(Case("zone new", f"{zp}/new?course_section_id={s['zsec']}", "teacher"))
    c.append(Case("zone destroy section pace", f"{zp}/{s['zsec_pace']}", "teacher", method="DELETE", write=True))
    # student_bulk_pace_edit_view (unregistered before)
    bv = f"/api/v1/courses/{crs}/bulk_student_enrollments/student_bulk_pace_edit_view"
    for q in ["", "?sort=1", "?sort=1&order=desc", "?per_page=2", "?per_page=2&page=2&sort=name",
              "?search_term=a", "?search_term=%25", f"?filter_section={sec_a}", f"?filter_section={sec_b}abc",
              "?filter_section=zz", f"?filter_section[]={sec_a}&filter_section[]={sec_b}",
              "?filter_pace_status=on-pace", "?filter_pace_status=off-pace", "?page=-3&per_page=0",
              "?page[]=1", "?student_enrollment_id=999999", "?student_enrollment_id=1"]:
        c.append(Case(f"bulk view {q or 'plain'}", bv + q, "teacher"))
    c.append(Case("bulk view student", bv, "s1"))
    c.append(Case("bulk view logged out", bv, None))
    c.append(Case("bulk view unpaced course", f"/api/v1/courses/{s['bare']}/bulk_student_enrollments/student_bulk_pace_edit_view", "teacher"))
    return c


def grading(s):
    root, sub = s["root"], s["sub"]
    gc, bare = s["gcourse"], s["bare"]
    c = []
    ap = f"/api/v1/accounts/{root}/grading_periods"
    for who in ("admin", "teacher", None):
        c.append(Case(f"account periods {who}", ap, who))
    c.append(Case("account periods paged", ap + "?per_page=1&page=2", "admin"))
    c.append(Case("sub account periods", f"/api/v1/accounts/{sub}/grading_periods", "admin"))
    c.append(Case("missing account periods", "/api/v1/accounts/999999/grading_periods", "admin"))
    # course batch_update (unregistered before)
    for label, course, who, body in [
        ("own set update", gc, "teacher", {"grading_periods": [{"id": s["gp1"], "title": "T1b", "end_date": "2026-03-15T00:00:00Z"}]}),
        ("own set new period", gc, "teacher", {"grading_periods": [{"title": "New", "start_date": "2026-05-01", "end_date": "2026-06-01"}]}),
        ("own set missing id", gc, "teacher", {"grading_periods": [{"id": 999999}]}),
        ("own set no list", gc, "teacher", {}),
        ("own set empty", gc, "teacher", {"grading_periods": []}),
        ("own set student", gc, "s1", {"grading_periods": []}),
        ("own set logged out", gc, None, {"grading_periods": []}),
        ("bare empty", bare, "teacher", {"grading_periods": []}),
        ("bare no list", bare, "teacher", {}),
        ("bare scalar item", bare, "teacher", {"grading_periods": ["x"]}),
        ("bare id item", bare, "teacher", {"grading_periods": [{"id": 5}]}),
        ("bare new item", bare, "teacher", {"grading_periods": [{"title": "N"}]}),
        ("bare student", bare, "s2", {"grading_periods": []}),
        ("missing course", 999999, "teacher", {"grading_periods": []}),
    ]:
        c.append(Case(f"course batch {label}", f"/api/v1/courses/{course}/grading_periods/batch_update", who,
                      method="PATCH", json_body=body, write=True))
    c.append(Case("course batch_update as an id", f"/api/v1/courses/{gc}/grading_periods/batch_update", "teacher"))
    c.append(Case("course batch_update put as an id", f"/api/v1/courses/{gc}/grading_periods/batch_update", "teacher",
                  method="PUT", json_body={"grading_periods": [{"title": "x"}]}, write=True))
    # logged out: each action loads its context, then refuses
    st = s["set"]
    for label, path, method, body in [
        ("set batch", f"/api/v1/grading_period_sets/{st}/grading_periods/batch_update", "PATCH", {"grading_periods": []}),
        ("missing set batch", "/api/v1/grading_period_sets/999999/grading_periods/batch_update", "PATCH", {"grading_periods": []}),
        ("sets index", f"/api/v1/accounts/{root}/grading_period_sets", "GET", None),
        ("sets create", f"/api/v1/accounts/{root}/grading_period_sets", "POST", {"grading_period_set": {"title": "x"}}),
        ("sets update", f"/api/v1/accounts/{root}/grading_period_sets/{st}", "PATCH", {"grading_period_set": {"title": "x"}}),
        ("sets destroy", f"/api/v1/accounts/{root}/grading_period_sets/{st}", "DELETE", None),
        ("period update", f"/api/v1/accounts/{root}/grading_periods/{s['p1']}", "PUT", {"grading_periods": [{"title": "x"}]}),
        ("period destroy", f"/api/v1/courses/{gc}/grading_periods/{s['gp1']}", "DELETE", None),
        ("api standards", f"/api/v1/courses/{gc}/grading_standards", "GET", None),
        ("api standard", f"/api/v1/accounts/{root}/grading_standards/1", "GET", None),
        ("api standard create", f"/api/v1/courses/{gc}/grading_standards", "POST", {"title": "x", "grading_scheme_entry": [{"name": "A", "value": 90}]}),
        ("standards json", f"/courses/{gc}/grading_standards.json", "GET", None),
        ("standard create json", f"/courses/{gc}/grading_standards.json", "POST", {"grading_standard": {"title": "x"}}),
        ("scheme details", f"/courses/{gc}/grading_schemes", "GET", None),
        ("scheme summaries", f"/accounts/{root}/grading_scheme_summaries", "GET", None),
        ("scheme default", f"/courses/{gc}/grading_schemes/default", "GET", None),
        ("account default scheme", f"/accounts/{root}/grading_schemes/account_default", "GET", None),
        ("scheme grouped", f"/accounts/{root}/grading_scheme_grouped", "GET", None),
        ("scheme create", f"/courses/{gc}/grading_schemes", "POST", {"title": "x", "data": [{"name": "A", "value": 0.9}], "points_based": False, "scaling_factor": 1}),
        ("scheme archive", f"/courses/{gc}/grading_schemes/1/archive", "POST", {}),
        ("scheme used", f"/accounts/{root}/grading_schemes/1/used_locations", "GET", None),
        ("missing course schemes", "/courses/999999/grading_schemes", "GET", None),
    ]:
        c.append(Case(f"logged out {label}", path, None, method=method, json_body=body, write=method != "GET"))
    # HTML requests to the JSON-only actions
    for label, path, method, body in [
        ("standard create", f"/courses/{gc}/grading_standards", "POST", {"grading_standard": {"title": "H"}}),
        ("scheme details", f"/courses/{gc}/grading_schemes", "GET", None),
        ("scheme summaries", f"/courses/{gc}/grading_scheme_summaries", "GET", None),
        ("scheme create", f"/courses/{gc}/grading_schemes", "POST", {"title": "H", "data": [{"name": "A", "value": 0.9}], "points_based": False, "scaling_factor": 1}),
        ("scheme default", f"/courses/{gc}/grading_schemes/default", "GET", None),
        ("scheme used", f"/accounts/{root}/grading_schemes/1/used_locations", "GET", None),
    ]:
        for who in ("teacher", "s1"):
            c.append(Case(f"html {label} {who}", path, who if label != "scheme used" else ("admin" if who == "teacher" else who),
                          method=method, accept=HTML, json_body=body, write=method != "GET"))
    # destroys whose cleanup runs inline in test mode
    c.append(Case("set destroy", f"/api/v1/accounts/{root}/grading_period_sets/{s['set']}", "admin",
                  method="DELETE", write=True))
    c.append(Case("legacy last period destroy", f"/api/v1/courses/{gc}/grading_periods/{s['gp1']}", "teacher",
                  method="DELETE", write=True))
    # pages: unauthorized in a context, and the non-API 404
    for who in ("s1", None):
        c.append(Case(f"course grading standards page {who}", f"/courses/{gc}/grading_standards", who, accept=HTML))
        c.append(Case(f"account grading standards page {who}", f"/accounts/{root}/grading_standards", who, accept=HTML))
        c.append(Case(f"account grading settings page {who}", f"/accounts/{root}/grading_settings", who, accept=HTML))
    c.append(Case("account grading settings teacher", f"/accounts/{root}/grading_settings", "teacher", accept=HTML))
    for accept, h, label in ((HTML, {}, "html"), ("application/json", {}, "json"), ("application/json", XHR, "xhr")):
        c.append(Case(f"scheme 404 {label}", f"/courses/{gc}/grading_schemes/999999", "teacher", accept=accept, headers=h))
        c.append(Case(f"used locations 404 {label}", f"/accounts/{root}/grading_schemes/999999/used_locations", "admin",
                      accept=accept, headers=h))
    c.append(Case("standard update 404 json", f"/courses/{gc}/grading_standards/999999", "teacher", method="PUT",
                  accept="application/json", json_body={"grading_standard": {"title": "x"}}, write=True))
    c.append(Case("scheme in a missing course", "/courses/999999/grading_schemes/1", "teacher"))
    return c


def modules(s):
    mc, m1, m2 = s["mcourse"], s["mm1"], s["mm2"]
    t1, t2 = s["mtag1"], s["mtag2"]
    big, nbig = "99999999999", "-99999999999"
    api = f"/api/v1/courses/{mc}/modules"
    c = []
    # module param shapes
    for label, mod in [("scalar", "x"), ("list", ["x"]), ("true", True), ("null", None), ("false", False),
                       ("float", 1.5), ("empty hash", {})]:
        c.append(Case(f"api module create {label}", api, "teacher", method="POST", json_body={"module": mod}, write=True))
        c.append(Case(f"api module update {label}", f"{api}/{m2}", "teacher", method="PUT", json_body={"module": mod}, write=True))
    c.append(Case("api module update empty string", f"{api}/{m2}", "teacher", method="PUT", json_body={"module": ""}, write=True))
    c.append(Case("api module create dropped attrs", api, "teacher", method="POST", write=True, json_body={"module": {
        "name": "Dropped", "require_sequential_progress": [1], "unlock_at": {"a": 1}, "publish_final_grade": [True]}}))
    c.append(Case("api module update dropped attrs", f"{api}/{m2}", "teacher", method="PUT", write=True, json_body={"module": {
        "name": ["n"], "require_sequential_progress": {"a": 1}, "unlock_at": ["x"], "publish_final_grade": {"a": 1}}}))
    c.append(Case("api module create list name", api, "teacher", method="POST", json_body={"module": {"name": ["n"]}}, write=True))
    # integer range: requirement_count raises before the save, position after
    for label, body in [("requirement_count", {"name": "R", "requirement_count": big}),
                        ("position", {"name": "P", "position": big}),
                        ("negative position", {"name": "N", "position": nbig})]:
        c.append(Case(f"api module create {label} range", api, "teacher", method="POST", json_body={"module": body}, write=True))
        c.append(Case(f"api module update {label} range", f"{api}/{m2}", "teacher", method="PUT", json_body={"module": body}, write=True))
    items = f"{api}/{m1}/items"
    for label, item in [("indent", {"type": "Assignment", "content_id": s["ma2"], "indent": big}),
                        ("position", {"type": "Assignment", "content_id": s["ma2"], "position": big}),
                        ("negative position", {"type": "Assignment", "content_id": s["ma2"], "position": nbig}),
                        ("url position", {"type": "ExternalUrl", "external_url": "not a url", "title": "u", "position": big}),
                        ("url indent", {"type": "ExternalUrl", "external_url": "not a url", "title": "u", "indent": big})]:
        c.append(Case(f"api item create {label} range", items, "teacher", method="POST", json_body={"module_item": item}, write=True))
    c.append(Case("api items bulk create range", items, "teacher", method="POST", write=True, json_body={"module_items": [
        {"type": "SubHeader", "title": "ok"}, {"type": "SubHeader", "title": "big", "indent": big}]}))
    for label, item in [("indent", {"indent": big}), ("indent move", {"indent": big, "module_id": m2}),
                        ("indent publish", {"indent": big, "published": False}),
                        ("position", {"position": big, "title": "Moved"}), ("negative position", {"position": nbig}),
                        ("position requirement", {"position": big, "completion_requirement": {"type": "must_view"}})]:
        c.append(Case(f"api item update {label} range", f"{items}/{t1}", "teacher", method="PUT",
                      json_body={"module_item": item}, write=True))
    # web actions
    web = f"/courses/{mc}/modules"
    c.append(Case("web module create requirement_count range", web, "teacher", method="POST", write=True,
                  form={"context_module[name]": "W", "context_module[requirement_count]": big}))
    c.append(Case("web module update requirement_count range", f"{web}/{m2}", "teacher", method="PUT", write=True,
                  form={"context_module[requirement_count]": big}))
    c.append(Case("web add_item indent range", f"{web}/{m1}/items", "teacher", method="POST", write=True,
                  form={"item[type]": "context_module_sub_header", "item[title]": "S", "item[indent]": big}))
    c.append(Case("web add_item position range", f"{web}/{m1}/items", "teacher", method="POST", write=True,
                  form={"item[type]": "context_module_sub_header", "item[title]": "S", "item[position]": big}))
    c.append(Case("web add_item both range", f"{web}/{m1}/items", "teacher", method="POST", write=True,
                  form={"item[type]": "context_module_sub_header", "item[title]": "S", "item[position]": big, "item[indent]": big}))
    c.append(Case("web update_item indent range", f"{web}/items/{t2}", "teacher", method="PUT", write=True,
                  form={"content_tag[indent]": big}))
    return c


SETS = {"pacing": pacing, "grading": grading, "modules": modules}
