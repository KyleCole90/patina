"""Gate 1 case sets for w22-grading."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    raw_body: bytes = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
GROUP_ROWS = "SELECT id, context_type, context_id, title, root_account_id, learning_outcome_group_id, workflow_state FROM learning_outcome_groups ORDER BY id"


def outcomes_rubrics(s):
    c, o, l = s["course"], s["outcome"], s["lors"]
    out = []
    # rubrics pages: legacy show (assets), not found, user rubrics
    for who in ["teacher", "admin", "student", None]:
        out += [
            Case(f"course rubric show {who}", f"/courses/{c}/rubrics/{s['rubric']}", who, accept=HTML),
            Case(f"course rubric missing {who}", f"/courses/{c}/rubrics/999999", who, accept=HTML),
            Case(f"course rubric acct bookmark {who}", f"/courses/{c}/rubrics/{s['acct_rubric']}", who, accept=HTML),
            Case(f"course rubrics index {who}", f"/courses/{c}/rubrics", who, accept=HTML),
            Case(f"acct rubric missing {who}", f"/accounts/{s['root']}/rubrics/999999", who, accept=HTML),
            Case(f"acct rubric show {who}", f"/accounts/{s['root']}/rubrics/{s['acct_rubric']}", who, accept=HTML),
            Case(f"user rubric missing {who}", f"/users/{s['teacher']}/rubrics/999999", who, accept=HTML),
            Case(f"user rubric show {who}", f"/users/{s['teacher']}/rubrics/{s['user_rubric']}", who, accept=HTML),
        ]
    # account outcomes tab
    for who in ["limited", "admin", "teacher"]:
        out.append(Case(f"acct outcomes {who}", f"/accounts/{s['root']}/outcomes", who, accept=HTML))
        out.append(Case(f"site admin outcomes {who}", f"/accounts/{s['site_admin']}/outcomes", who, accept=HTML))
    # outcome_result redirects
    for k in sorted(l):
        for who in ["teacher", "student"]:
            out.append(Case(f"outcome_result {k} {who}", f"/courses/{c}/outcomes/{o}/results/{l[k]}", who, accept=HTML))
    # account_chain creates the accounts' root groups (write)
    for who in ["teacher", "fr"]:
        out.append(Case(f"course account_chain {who}", f"/api/v1/courses/{c}/outcome_groups/account_chain", who, write=True, rows=GROUP_ROWS))
        out.append(Case(f"course account_chain p2 {who}", f"/api/v1/courses/{c}/outcome_groups/account_chain?per_page=1&page=2", who, write=True, rows=GROUP_ROWS))
    out.append(Case("course account_chain bad page", f"/api/v1/courses/{c}/outcome_groups/account_chain?page=abc", "teacher", write=True, rows=GROUP_ROWS))
    out.append(Case("sub2 account_chain admin", f"/api/v1/accounts/{s['sub2']}/outcome_groups/account_chain", "admin", write=True, rows=GROUP_ROWS))
    out.append(Case("course account_chain student", f"/api/v1/courses/{c}/outcome_groups/account_chain", "student", write=True, rows=GROUP_ROWS))
    # rubric assessments style=full: `hide_points(user)` under restrict_quantitative_data
    for who in ["teacher", "admin"]:
        out.append(Case(f"rqd rubric full {who}", f"/api/v1/courses/{s['rqd']}/rubrics/{s['rqd_rubric']}?include[]=assessments&style=full", who))
        out.append(Case(f"rqd rubric graded full {who}", f"/api/v1/courses/{s['rqd']}/rubrics/{s['rqd_rubric']}?include[]=graded_assessments&style=full", who))
    # auditable assignments: AnonymousOrModerationEvent on save/destroy
    def rubric_form(asg):
        return {"rubric[title]": "New Audited", "rubric[criteria][0][description]": "Crit", "rubric[criteria][0][points]": "4", "rubric[criteria][0][id]": "c1", "rubric[criteria][0][ratings][0][id]": "r1",
                "rubric[criteria][0][ratings][0][description]": "Full", "rubric[criteria][0][ratings][0][points]": "4",
                "rubric_association[association_type]": "Assignment", "rubric_association[association_id]": str(asg),
                "rubric_association[purpose]": "grading", "rubric_association[use_for_grading]": "1"}
    out.append(Case("plain rubric create", f"/courses/{c}/rubrics", "teacher", method="POST", form=rubric_form(s["asg"]), write=True))
    out.append(Case("audited rubric create moderated", f"/courses/{c}/rubrics", "teacher", method="POST", form=rubric_form(s["mod_asg"]), write=True))
    out.append(Case("audited rubric create anonymous", f"/courses/{c}/rubrics", "teacher", method="POST", form=rubric_form(s["anon_asg"]), write=True))
    out.append(Case("audited rubric update", f"/courses/{c}/rubrics/{s['aud_rubric']}", "teacher", method="PUT", form=rubric_form(s["anon_asg"]), write=True))
    out.append(Case("audited rubric destroy", f"/courses/{c}/rubrics/{s['aud_rubric']}", "teacher", method="DELETE", write=True))
    out.append(Case("audited rubric destroy student", f"/courses/{c}/rubrics/{s['aud_rubric']}", "student", method="DELETE", write=True))
    # outcome owner row gone: `nil.grants_right?`
    out.append(Case("ghost outcome show", f"/api/v1/outcomes/{s['ghost']}", "teacher"))
    out.append(Case("ghost outcome links", f"/api/v1/courses/{c}/outcome_group_links?outcome_style=full", "teacher"))
    # live assessment results: `save!` validation
    la = f"/api/v1/courses/{c}/live_assessments/{s['la']}/results"
    st = str(s["student"])
    bodies = {
        "ok": [{"passed": "no", "assessed_at": "2026-01-02T03:04:05Z", "links": {"user": st}}],
        "nil passed": [{"assessed_at": "2026-01-02T03:04:05Z", "links": {"user": st}}],
        "nil both": [{"links": {"user": st}}],
        "blank passed": [{"passed": "", "assessed_at": "2026-01-02", "links": {"user": st}}],
        "bad time": [{"passed": True, "assessed_at": "garbage", "links": {"user": st}}],
        "num zero": [{"passed": 0, "assessed_at": "2026-01-02", "links": {"user": st}}],
        "second bad": [{"passed": True, "assessed_at": "2026-01-02", "links": {"user": st}},
                       {"passed": None, "assessed_at": "2026-01-02", "links": {"user": st}}],
        "group order": [{"passed": True, "assessed_at": "2026-01-02", "links": {"user": st}},
                        {"passed": True, "assessed_at": "2026-01-02", "links": {"user": "999999"}},
                        {"assessed_at": "2026-01-02", "links": {"user": st}}],
    }
    for name, results in bodies.items():
        out.append(Case(f"la results {name}", la, "teacher", method="POST", json_body={"results": results}, write=True, rows=LA_ROWS))
    out.append(Case("la results student", la, "student", method="POST", json_body={"results": bodies["ok"]}, write=True, rows=LA_ROWS))
    return out


LA_ROWS = "SELECT id, assessment_id, assessor_id, user_id, passed, assessed_at FROM live_assessments_results ORDER BY id"
SETS = {"or": outcomes_rubrics}


TAG_ROWS = ("SELECT id, context_module_id, content_type, content_id, title, workflow_state, position, indent FROM content_tags ORDER BY id; "
            "SELECT id, could_be_locked FROM wiki_pages ORDER BY id; SELECT id, could_be_locked FROM quizzes ORDER BY id; "
            "SELECT id, could_be_locked FROM discussion_topics ORDER BY id")


def modules_add(s):
    c = s["course"]
    out = []
    items = [("dead page", "wiki_page", s["dead_page"]), ("live page", "wiki_page", s["live_page"]),
             ("quiz asg", "assignment", s["quiz_asg"]), ("topic asg", "assignment", s["topic_asg"]),
             ("page asg", "assignment", s["page_asg"]), ("orphan asg", "assignment", s["orphan_asg"])]
    for m in ["mod", "umod"]:
        for name, kind, iid in items:
            out.append(Case(f"web add_item {name} {m}", f"/courses/{c}/modules/{s[m]}/items", "teacher", method="POST",
                            form={"item[type]": kind, "item[id]": str(iid)}, write=True, rows=TAG_ROWS))
            api_type = {"wiki_page": "Page", "assignment": "Assignment"}[kind]
            body = {"module_item[type]": api_type}
            if api_type == "Page":
                body["module_item[page_url]"] = {"dead page": "dead-page", "live page": "live-page"}[name]
            else:
                body["module_item[content_id]"] = str(iid)
            out.append(Case(f"api add {name} {m}", f"/api/v1/courses/{c}/modules/{s[m]}/items", "teacher", method="POST",
                            form=body, write=True, rows=TAG_ROWS))
    out.append(Case("api add page by id dead", f"/api/v1/courses/{c}/modules/{s['mod']}/items", "teacher", method="POST",
                    form={"module_item[type]": "WikiPage", "module_item[content_id]": str(s["dead_page"]), "module_item[page_url]": "dead-page"}, write=True, rows=TAG_ROWS))
    out.append(Case("web add_item student", f"/courses/{c}/modules/{s['mod']}/items", "student", method="POST",
                    form={"item[type]": "assignment", "item[id]": str(s["quiz_asg"])}, write=True, rows=TAG_ROWS))
    # renaming the front page through its module item
    out.append(Case("rename front page", f"/courses/{c}/modules/items/{s['front_tag']}", "teacher", method="PUT",
                    form={"content_tag[title]": "Renamed Front"}, write=True,
                    rows="SELECT id, title, url, workflow_state FROM wiki_pages ORDER BY id; SELECT id, front_page_url, has_no_front_page FROM wikis ORDER BY id"))
    # MODULE_FILE_DETAILS with usage rights
    # (the student's classic index markup differs from Rails' whitespace and
    # comments throughout, before this wave: see the w22-grading report)
    out.append(Case("modules index teacher", f"/courses/{c}/modules", "teacher", accept=HTML))
    for who in ["teacher", "student"]:
        out.append(Case(f"modules progressions {who}", f"/courses/{c}/modules/progressions", who, accept=HTML))
    return out


SETS["mod"] = modules_add


def module_pages(s):
    out = []
    for name, path in [
        ("no wiki", f"/courses/{s['empty']}/modules"),
        ("usage rights home", f"/courses/{s['course']}"),
        ("HTML progressions", f"/courses/{s['empty']}/modules/progressions"),
        ("JSON progressions", f"/courses/{s['empty']}/modules/progressions.json"),
    ]:
        for who in ["teacher", "student", "outsider", None]:
            out.append(Case(f"{name} {who}", path, who, accept=HTML, write=True))
    for who in ["teacher", "student", "outsider", None]:
        for kind, item_id in [("assignment", s["page_asg"]), ("wiki_page", s["graded_page"])]:
            out.append(Case(f"add graded page by {kind} {who}", f"/courses/{s['course']}/modules/{s['mod']}/items",
                            who, method="POST", form={"item[type]": kind, "item[id]": str(item_id)}, write=True))
    for who in ["kt", "ks", "outsider", None]:
        out.append(Case(f"K5 modules {who}", f"/courses/{s['subject']}/modules", who, accept=HTML, write=True))
    for suffix in ["", f"/{s['paths_mod']}/items_html", f"/{s['paths_mod']}/module_html",
                   f"/bulk_items_html?module_ids[]={s['paths_mod']}"]:
        for who in ["teacher", "student", "outsider", None]:
            out.append(Case(f"paths {suffix} {who}", f"/courses/{s['paths']}/modules{suffix}", who,
                            accept=HTML, write=True))
    for who in ["teacher", "student", "outsider", None]:
        api = f"/api/v1/courses/{s['paths']}/modules/{s['publish_mod']}"
        items = f"/api/v1/courses/{s['paths']}/modules/{s['paths_mod']}/items"
        for label, typ, asset, url in [
            ("message", "Lti::MessageHandler", s["message"], "https://lti2.example.com/launch"),
            ("missing", "Lti::MessageHandler", 999999, "https://lti2.example.com/launch"),
            ("1.3", "ExternalTool", s["tool13"], "https://third.example.com/launch"),
            ("tie", "ExternalTool", 0, "https://tie.example.com/path"),
        ]:
            if who != "teacher" and label not in ("message", "1.3"):
                continue
            out.append(Case(f"launch web {label} {who}", f"/courses/{s['paths']}/modules/{s['paths_mod']}/items",
                            who, method="POST", form={"item[type]": typ, "item[id]": str(asset), "item[url]": url,
                                                     "item[title]": "Launch", "item[custom_params]": '{"valid":"ok","nested":{}}'}, write=True))
            out.append(Case(f"launch api {label} {who}", items, who, method="POST",
                            form={"module_item[type]": typ, "module_item[content_id]": str(asset),
                                  "module_item[external_url]": url, "module_item[title]": "Launch"}, write=True))
        for label, url in [("NFC", "HTTPS://example.net:443/e\u0301té résumé?a[]=☃#café"),
                           ("invalid host", "https://é.example.net/à"), ("relative", "example.net/Å%2fπ/")]:
            out.append(Case(f"unicode link {label} {who}", items, who, method="POST",
                            form={"module_item[type]": "ExternalUrl", "module_item[title]": "Résumé",
                                  "module_item[external_url]": url}, write=True))
        for name, attrs in [
            ("position", {"position": "1", "type": "ExternalUrl", "title": "Invalid"}),
            ("move", {"module_id": str(s["publish_mod"])}),
            ("publish", {"published": "true"}),
            ("move and publish", {"module_id": str(s["publish_mod"]), "published": "true"}),
        ]:
            attrs["external_url"] = "javascript:alert(1)"
            post = name == "position"
            out.append(Case(f"invalid link {name} {who}", items if post else f"{items}/{s['url_tag']}",
                            who, method="POST" if post else "PUT",
                            form={f"module_item[{k}]": v for k, v in attrs.items()}, write=True))
        out.append(Case(f"stream module publish {who}", f"/api/v1/courses/{s['paths']}/modules/{s['stream_mod']}",
                        who, method="PUT", form={"module[published]": "true", "module[skip_content_tags]": "true"}, write=True))
        out.append(Case(f"stream topic add {who}", f"/courses/{s['paths']}/modules/{s['stream_mod']}/items",
                        who, method="POST", form={"item[type]": "discussion_topic", "item[id]": str(s["forum"])}, write=True))
        out.append(Case(f"wiki bulk publish {who}", api, who, method="PUT",
                        form={"module[published]": "true"}, write=True))
        for name, tag, attrs in [
            ("publish", "graded_tag", {"published": "true"}),
            ("scheduled", "scheduled_tag", {"published": "true"}),
            ("combine", "graded_tag", {"published": "true", "title": "Published"}),
            ("duplicate", "graded_tag", {"title": "Duplicate"}),
            ("invalid", "graded_tag", {"title": "Duplicate-2"}),
        ]:
            out.append(Case(f"wiki {name} {who}", f"{api}/items/{s[tag]}", who, method="PUT",
                            form={f"module_item[{k}]": v for k, v in attrs.items()}, write=True))
        out.append(Case(f"wiki web rename {who}", f"/courses/{s['paths']}/modules/items/{s['graded_tag']}",
                        who, method="PUT", form={"content_tag[title]": "Reading"}, write=True))
        out.append(Case(f"legacy quiz {who}", f"/courses/{s['public_course']}/modules/items/{s['legacy_tag']}",
                        who, accept=HTML, write=True))
        for display in ["in_nav_context", "full_width", "full_width_with_nav", "borderless", "in_rce", "unknown"]:
            if who != "teacher" and display != "in_nav_context":
                continue
            out.append(Case(f"tool {display} {who}", f"/courses/{s['paths']}/modules/items/{s['tool_tag']}?display={display}",
                            who, accept=HTML, write=True))
    for who in ["teacher", "student", None]:
        path = f"/api/v1/courses/{s['paced']}/modules/{s['pm']}"
        out.append(Case(f"paced module destroy {who}", path, who, method="DELETE", write=True))
        out.append(Case(f"paced item destroy {who}", path + f"/items/{s['pt']}", who, method="DELETE", write=True))
    for who in ["teacher", "student", "outsider", None]:
        for key in ["0", "1", "invalid"]:
            tag, choice = s["selections"].get(key, [s["selections"]["0"][0], 999999])
            params = {"assignment_set_id": choice}
            if who == "teacher":
                params["student_id"] = s["student"]
            path = f"/api/v1/courses/{s['paths']}/modules/{s['paths_mod']}/items/{tag}/select_mastery_path"
            out.append(Case(f"select path {key} {who}", path, who, method="POST", form=params, write=True))
    for who in ["teacher", "student", None]:
        for name, (mod, tag, publish) in s["asset_tags"].items():
            path = f"/api/v1/courses/{s['assets']}/modules/{mod}"
            out.append(Case(f"asset {name} {who}", f"{path}/items/{tag}", who, method="PUT",
                            form={"module_item[published]": str(publish).lower()}, write=True))
            if name.startswith("assignment"):
                out.append(Case(f"bulk asset {name} {who}", path, who, method="PUT",
                                form={"module[published]": str(publish).lower()}, write=True))
    for who in ["teacher", "student", None]:
        for bad in ["abc", f"{s['mod']}extra", f"0~{s['mod']}"]:
            out.append(Case(f"module id {bad} {who}", f"/api/v1/courses/{s['course']}/modules/{bad}", who, write=True))
    for who in ["teacher", "student", None]:
        for name, course, mod in [("files", s["course"], s["files_mod"]),
                                  ("requirements", s["paths"], s["copy_mod"]),
                                  ("rubric", s["course"], s["rubric_mod"])]:
            out.append(Case(f"duplicate module {name} {who}", f"/api/v1/courses/{course}/modules/{mod}/duplicate",
                            who, method="POST", form={}, write=True))
        out.append(Case(f"duplicate rubric assignment {who}", f"/api/v1/courses/{s['course']}/modules/items/{s['rubric_tag']}/duplicate",
                        who, method="POST", form={}, write=True))
        out.append(Case(f"duplicate checkpoints {who}", f"/api/v1/courses/{s['course']}/modules/items/{s['cp_tag']}/duplicate",
                        who, method="POST", form={}, write=True))
        for name, tag in s["raw_tags"].items():
            out.append(Case(f"rename linked {name} {who}", f"/api/v1/courses/{s['course']}/modules/{s['cross']}/items/{tag}",
                            who, method="PUT", form={"module_item[title]": "Renamed"}, write=True))
            out.append(Case(f"duplicate linked {name} {who}", f"/api/v1/courses/{s['course']}/modules/items/{tag}/duplicate",
                            who, method="POST", form={}, write=True))
    for kind, tag in s["tags"].items():
        for who in ["teacher", "student", "outsider", None]:
            out.append(Case(f"override {kind} {who}", f"/courses/{s['lock_course']}/modules/items/{tag}",
                            who, accept=HTML, write=True))
        out.append(Case(f"override {kind} fr", f"/courses/{s['lock_course']}/modules/items/{tag}",
                        "student", headers={"Accept-Language": "fr"}, accept=HTML, write=True))
    return out


SETS["module_pages"] = module_pages


def submission_validation(s):
    c, a, uid = s["course"], s["work"], s["student"]
    path = f"/api/v1/courses/{c}/assignments/{a}/submissions/{uid}"
    out = []
    for name, params in [
        ("invalid status", {"late_policy_status": "unknown"}),
        ("invalid sticker", {"sticker": "unknown"}),
        ("empty sticker", {"sticker": ""}),
        ("negative late", {"late_policy_status": "late", "seconds_late_override": "-10"}),
        ("negative ignored", {"late_policy_status": "none", "seconds_late_override": "-10"}),
        ("combined", {"sticker": "x", "late_policy_status": "x"}),
        ("after grade", {"posted_grade": "3", "late_policy_status": "x"}),
    ]:
        out.append(Case(name, path, "teacher", method="PUT", write=True,
                        form={f"submission[{k}]": v for k, v in params.items()}))
    for who in ["teacher", "student", None]:
        out.append(Case(f"period with late policy {who}", f"/api/v1/courses/{c}/grading_periods/{s['period']}",
                        who, method="DELETE", write=True))
        out.append(Case(f"gradebook status {who}", f"/courses/{c}/gradebook/update_submission.json",
                        who, method="POST", write=True, form={"submission[assignment_id]": a,
                        "submission[user_id]": uid, "submission[late_policy_status]": "bad"}))
        for label, aid in s["quiz_edges"].items():
            out.append(Case(f"sync quiz {label} {who}", f"/api/v1/courses/{c}/assignments/{aid}/submissions/{uid}",
                            who, method="PUT", write=True, form={"submission[posted_grade]": "7"}))
        out.append(Case(f"quiz sticker {who}", f"/api/v1/courses/{c}/assignments/{s['quiz_asg']}/submissions/{uid}",
                        who, method="PUT", write=True, form={"submission[sticker]": "apple"}))
        for value in ["", "999999"]:
            out.append(Case(f"stale annotation {value} {who}", f"/api/v1/courses/{c}/assignments/{s['annotation']}/submissions",
                            who, method="POST", write=True, form={"submission[submission_type]": "student_annotation",
                            "submission[annotatable_attachment_id]": value}))
    # Non-API aliases use the same actions but Rails' web session and error pages.
    prefix = f"/courses/{c}/quizzes/{s['quiz']}"
    group = f"/groups/{s['group']}"
    for who in ["teacher", "student", None]:
        for label, method, suffix, form in [
            ("groups", "GET", "/groups", None),
            ("group", "GET", group, None),
            ("missing group", "GET", "/groups/999999", None),
            ("update group", "PUT", group, {"quiz_groups[][name]": "Two"}),
            ("destroy group", "DELETE", group, None),
            ("reorder", "POST", f"{group}/reorder", {"order[][id]": "999999", "order[][type]": "question"}),
            ("quiz", "PUT", "", {"quiz[title]": "New title"}),
            ("question", "PUT", "/questions/999999", {"question[question_name]": "Two"}),
            ("score", "PATCH", f"/submissions/{s['qs']}", {"quiz_submissions[][attempt]": "1"}),
        ]:
            out.append(Case(f"quiz alias {label} {who}", prefix + suffix, who, method=method, form=form, write=True))
    return out


SETS["submission_validation"] = submission_validation


def rubric_edges(s):
    c, o, a = s["course"], s["outcome"], s["rqd_asg"]
    out = [case for case in outcomes_rubrics(s)
           if any(part in case.name for part in ["rubric", "outcome_result", "acct outcomes", "site admin outcomes"])]
    for suffix in ["", f"/{s['rubric']}"]:
        out.append(Case(f"legacy rubric {suffix or 'index'} fr", f"/courses/{c}/rubrics{suffix}", "fr", accept=HTML, write=True))
    create = next(case for case in out if case.name == "plain rubric create")
    out.append(Case("criterion link", create.path, "teacher", method="POST",
                    form={**create.form, "rubric[criteria][0][long_description]":
                          'Café <b>food</b> & "tea" https://example.com/café?q=1&b=2.\nwww.example.org'}, write=True))
    out.append(Case("rubric URL", create.path, "teacher", method="POST",
                    form={**{key: val for key, val in create.form.items() if key.startswith("rubric[")},
                          "rubric_association[url]": "https://example.com/"}, write=True))
    for who in ["teacher", "student", None]:
        for label, items in [
            ("valid", [{"outcome_id": o, "position": 0}]),
            ("invalid", [{"outcome_id": 999999, "position": 1}]),
            ("empty", []),
        ]:
            out.append(Case(f"order {label} {who}", f"/api/v1/courses/{c}/assign_outcome_order", who,
                            method="POST", json_body=items, write=True))
        csv = b"vendor_guid,title,description,object_type\r\nreading,Reading,Skills,outcome\r\n"
        out.append(Case(f"csv import {who}", f"/api/v1/courses/{c}/outcome_imports?extension=csv", who,
                        method="POST", headers={"Content-Type": "text/csv"}, raw_body=csv, write=True))
        for desc, path in [
            ("rubric", f"/api/v1/courses/{c}/rubrics/upload"),
            ("assessment", f"/courses/{s['rqd']}/assignments/{a}/rubric/assessments/imports"),
            ("outcome", f"/api/v1/courses/{c}/outcome_imports"),
        ]:
            multipart = (b'--w23grading\r\nContent-Disposition: form-data; name="attachment"; filename="import.csv"\r\n'
                         b'Content-Type: text/csv\r\n\r\n' + csv + b'\r\n--w23grading--\r\n')
            out.append(Case(f"{desc} multipart {who}", path, who, method="POST",
                            headers={"Content-Type": "multipart/form-data; boundary=w23grading"},
                            raw_body=multipart, write=True))
            out.append(Case(f"{desc} upload missing {who}", path, who, method="POST", form={"unused":"1"}, write=True))
            out.append(Case(f"{desc} upload JSON {who}", path, who, method="POST", json_body={"attachment":"bad"}, write=True))
            for val in ["bad", ""]:
                out.append(Case(f"{desc} upload {val or 'empty'} {who}", path, who, method="POST",
                                form={"attachment": val}, write=True))
        for mode in ["student_sis_id", "student_integration_id", "student_login_id"]:
            out.append(Case(f"sort by {mode} {who}", f"/api/v1/courses/{c}/outcome_rollups?sort_by={mode}", who))
        for suffix in ["", ".csv"]:
            out.append(Case(f"web rollups {suffix} {who}", f"/courses/{c}/outcome_rollups{suffix}", who))
        for params in ["", "?sort=recent", "?sort=highest&page=2", "?page=invalid"]:
            out.append(Case(f"outcomes show {params} {who}", f"/courses/{c}/outcomes/{o}{params}", who, accept=HTML))
        for asset in [f"rubric_{s['rubric']}", "unknown_123", f"course_{c}"]:
            out.append(Case(f"align {asset} {who}", f"/courses/{c}/outcomes/{o}/alignments", who, method="POST",
                            form={"asset_string": asset}, write=True))
    for case in out:
        case.write = True
        case.rows = None
    return out


SETS["rubric_edges"] = rubric_edges


def submission_notices(s):
    c, uid, work = s["course"], s["student"], s["work"]
    out = []
    for who in ["teacher", "student", None]:
        out.append(Case(f"unmute French course {who}", f"/courses/{s['french']}/assignments/{s['note']}/mute", who,
                        method="PUT", headers={"X-Requested-With": "XMLHttpRequest"}, form={"status": "false"}, write=True))
        for state, aid in s["notices"].items():
            out.append(Case(f"unmute {state} {who}", f"/courses/{c}/assignments/{aid}/mute", who,
                            method="PUT", form={"status": "false"}, write=True))
            out.append(Case(f"unmute JSON {state} {who}", f"/courses/{c}/assignments/{aid}/mute", who,
                            method="PUT", headers={"X-Requested-With":"XMLHttpRequest"}, form={"status":"false"}, write=True))
        for item in ["work", "late", "again", "lookup"]:
            out.append(Case(f"send {item} {who}", f"/api/v1/courses/{c}/assignments/{s[item]}/submissions", who,
                            method="POST", form={"submission[submission_type]": "online_text_entry",
                                                 "submission[body]": "Another attempt"}, write=True))
        for kind, key, val in [("grade", "submission[posted_grade]", "7"), ("status", "submission[sticker]", "apple"),
                               ("comment", "comment[text_comment]", "Good start")]:
            out.append(Case(f"{kind} with notices {who}", f"/api/v1/courses/{c}/assignments/{work}/submissions/{uid}", who,
                            method="PUT", form={key: val}, write=True))
    return out


SETS["submission_notices"] = submission_notices

def outcome_callbacks(s):
    c, o = s["course"], s["outcome"]
    out = []
    for who in ["teacher", "student", None]:
        for desc, values in [
            ("rename", {"title": "New title"}),
            ("unchanged", {"title": "O1"}),
            ("calculation", {"calculation_method": "latest"}),
        ]:
            out.append(Case(f"outcome {desc} {who}", f"/api/v1/outcomes/{o}", who, method="PUT", json_body=values, write=True))
        ratings = [{"points": 7, "description": "Proficient", "color": "111111", "mastery": True},
                   {"points": 0, "description": "Insufficient", "color": "222222", "mastery": False}]
        for route, actor in [(f"courses/{c}", who), (f"accounts/{s['root']}", "admin" if who == "teacher" else who)]:
            out.append(Case(f"proficiency {route} {who}", f"/api/v1/{route}/outcome_proficiency", actor,
                            method="POST", json_body={"ratings": ratings}, write=True))
        path = f"/api/v1/courses/{c}/learning_mastery_gradebook_settings"
        out.append(Case(f"lmgb read {who}", path, who, write=True))
        out.append(Case(f"lmgb update {who}", path, who, method="PUT",
                        json_body={"learning_mastery_gradebook_settings": {"show_student_avatars": True}}, write=True))
        for desc, extra in [("existing", {}), ("cross-course", {"rubric_association[rubric_id]": s["user_rubric"]}),
                            ("missing", {"rubric_association[association_id]": "999999"})]:
            params = {"rubric_association[association_type]": "Assignment",
                      "rubric_association[association_id]": s["anon_asg"],
                      "rubric_association[rubric_id]": s["rubric"], "rubric_association[purpose]": "grading",
                      "rubric_association[use_for_grading]": "1", **extra}
            out.append(Case(f"grading association {desc} {who}", f"/courses/{c}/rubric_associations", who, method="POST", form=params, write=True))
        actor = "admin" if who == "teacher" else who
        path = f"/api/v1/global/outcome_groups/{s['global_root']}"
        out.append(Case(f"global async import {actor}", path + "/import", actor, method="POST",
                        form={"source_outcome_group_id": s["global_child"], "async": "1"}, write=True))
        out.append(Case(f"global create attachment {actor}", path + "/outcomes", actor, method="POST",
                        form={"title": "Global item", "description": f'<a href="/courses/{c}/files/9999">file</a>'}, write=True))
        out.append(Case(f"outcome links {who}", f"/api/v1/courses/{c}/outcome_group_links?outcome_style=full", who, write=True))
        out.append(Case(f"academic migration {actor}", f"/api/v1/global/outcomes_import/migration_status/{s['migration']}", actor, write=True))
        out.append(Case(f"contributing scores {who}", f"/api/v1/courses/{c}/outcomes/{o}/contributing_scores", who, write=True))
        for name in ["outcomes.alignments", "assignments", "alignments"]:
            out.append(Case(f"result {name} {who}", f"/api/v1/courses/{c}/outcome_results?include[]={name}", who, write=True))
        for op in ["assignment?id=999999", "refresh_lti_attachment?submission_id=999999&attachment_id=999999",
                   "refresh_lti_attachment?submission_id=1", "md5", "shard", "pending", "error2305", "expired"]:
            out.append(Case(f"repair {op} {actor}", "/api/v1/support_helpers/turnitin/" + op, actor, write=True))
    return out


SETS["outcome_callbacks"] = outcome_callbacks
