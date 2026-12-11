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
