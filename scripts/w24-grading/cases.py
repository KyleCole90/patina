"""Gate 1 case sets for w24-grading."""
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
SETS = {}


def tool_items(s):
    c = s["course"]
    out = []
    displays = ["", "borderless", "in_rce", "full_width", "full_width_in_context", "in_nav_context",
                "full_width_with_nav", "default", "in_context", "bogus", "%20"]
    for who in ["teacher", "student"]:
        for d in displays:
            q = f"?display={d}" if d else ""
            out.append(Case(f"tool item display={d or 'none'} {who}", f"/courses/{c}/modules/items/{s['tool_tag']}{q}",
                            who, accept=HTML, write=True))
        out.append(Case(f"wide tool item {who}", f"/courses/{c}/modules/items/{s['wide_tag']}", who, accept=HTML, write=True))
        out.append(Case(f"wide tool item default {who}", f"/courses/{c}/modules/items/{s['wide_tag']}?display=default",
                        who, accept=HTML, write=True))
        out.append(Case(f"tab tool item borderless {who}", f"/courses/{c}/modules/items/{s['tab_tag']}?display=borderless",
                        who, accept=HTML, write=True))
    for who in ["outsider", None]:
        out.append(Case(f"tool item display=borderless {who}", f"/courses/{c}/modules/items/{s['tool_tag']}?display=borderless",
                        who, accept=HTML, write=True))
    return out


SETS["tool_items"] = tool_items


def rubric_destroy(s):
    c = s["course"]
    out = []
    for who in ["teacher", "student"]:
        out.append(Case(f"rubric association destroy {who}", f"/courses/{c}/rubric_associations/{s['ra']}", who,
                        method="DELETE", write=True))
        out.append(Case(f"quiz destroy {who}", f"/api/v1/courses/{c}/quizzes/{s['quiz']}", who, method="DELETE", write=True))
    return out


SETS["rubric_destroy"] = rubric_destroy


def llm(s):
    a = s["ai"]
    base = {"rubric[title]": "Generated", "rubric[criteria_via_llm]": "1", "rubric[free_form_criterion_comments]": "0"}
    assoc = {"rubric_association[association_type]": "Assignment", "rubric_association[association_id]": str(s["ai_asg"]),
             "rubric_association[purpose]": "grading", "rubric_association[use_for_grading]": "1"}
    course_assoc = {"rubric_association[association_type]": "Course", "rubric_association[association_id]": str(a),
                    "rubric_association[purpose]": "bookmark"}
    out = []
    for accept_name, accept in [("json", "application/json, text/javascript, */*; q=0.01"), ("html", HTML)]:
        for who in ["teacher", "student"]:
            out += [
                Case(f"llm create assignment {accept_name} {who}", f"/courses/{a}/rubrics", who, method="POST", accept=accept,
                     form={**base, **assoc}, write=True),
                Case(f"llm create course {accept_name} {who}", f"/courses/{a}/rubrics", who, method="POST", accept=accept,
                     form={**base, **course_assoc}, write=True),
                Case(f"llm create bare {accept_name} {who}", f"/courses/{a}/rubrics", who, method="POST", accept=accept,
                     form=base, write=True),
                Case(f"llm update {accept_name} {who}", f"/courses/{a}/rubrics/{s['ai_rubric']}", who, method="PUT",
                     accept=accept, form={**base, **assoc}, write=True),
                Case(f"llm update ff {accept_name} {who}", f"/courses/{a}/rubrics/{s['ai_rubric']}", who, method="PUT",
                     accept=accept, form={**base, "rubric[free_form_criterion_comments]": "1", **assoc}, write=True),
            ]
    return out


SETS["llm"] = llm


def legacy_fr(s):
    c, r = s["course"], s["root"]
    out = []
    for who in ["fr", "teacher"]:
        out.append(Case(f"course rubrics {who}", f"/courses/{c}/rubrics", who, accept=HTML, write=True))
        out.append(Case(f"course rubric {who}", f"/courses/{c}/rubrics/{s['legacy']}", who, accept=HTML, write=True))
    for who in ["fradmin", "fr"]:
        out.append(Case(f"account rubrics {who}", f"/accounts/{r}/rubrics", who, accept=HTML, write=True))
        out.append(Case(f"account rubric {who}", f"/accounts/{r}/rubrics/{s['acct_rubric']}", who, accept=HTML, write=True))
    return out


SETS["legacy_fr"] = legacy_fr


def portfolio(s):
    out = []
    for who in ["student", "teacher", None]:
        out.append(Case(f"portfolio url submission {who}",
                        f"/eportfolios/{s['portfolio']}/entries/{s['entry']}/submissions/{s['url_sub']}", who, accept=HTML,
                        write=True))
    return out


SETS["portfolio"] = portfolio


def pv5(s):
    """Needs PV5=1 and the pv5-fake-7 container (responses keyed by id suffix)."""
    out = []
    qid = lambda k: f"00000000-0000-4000-8000-0000000000{k}"
    st = s["student"]
    for who in ["admin", "student", "teacher", None]:
        out.append(Case(f"pv5 query {who}", f"/api/v1/users/{st}/page_views/query", who, method="POST",
                        json_body={"start_date": "2026-01-01", "end_date": "2026-02-01", "results_format": "csv"}, write=True))
        out.append(Case(f"pv5 poll {who}", f"/api/v1/users/{st}/page_views/query/{qid('01')}", who, write=True))
        out.append(Case(f"pv5 results {who}", f"/api/v1/users/{st}/page_views/query/{qid('01')}/results", who))
        out.append(Case(f"pv5 batch {who}", "/api/v1/users/page_views/query", who, method="POST",
                        json_body={"start_date": "2026-01-01", "end_date": "2026-02-01", "results_format": "csv",
                                   "user_ids": [st]}, write=True))
    for body in [{}, {"start_date": "2026-01-01"}, {"start_date": "x", "end_date": "2026-02-01", "results_format": "csv"},
                 {"start_date": "2026-01-02", "end_date": "2026-02-01", "results_format": "csv"},
                 {"start_date": "2026-03-01", "end_date": "2026-02-01", "results_format": "csv"},
                 {"start_date": "2026-01-01", "end_date": "2026-02-01", "results_format": "xml"}]:
        out.append(Case(f"pv5 query body {body}", f"/api/v1/users/{st}/page_views/query", "admin", method="POST",
                        json_body=body, write=True))
        out.append(Case(f"pv5 batch body {body}", "/api/v1/users/page_views/query", "admin", method="POST",
                        json_body=dict(body, user_ids=[st]), write=True))
    out.append(Case("pv5 batch no users", "/api/v1/users/page_views/query", "admin", method="POST",
                    json_body={"start_date": "2026-01-01", "end_date": "2026-02-01", "results_format": "csv"}, write=True))
    out.append(Case("pv5 query fr", f"/api/v1/users/{s['fr']}/page_views/query", "fr", method="POST",
                    json_body={"start_date": "2026-01-01", "end_date": "2026-02-01", "results_format": "csv"}, write=True))
    for k in ["01", "02", "03", "04", "05", "06", "07", "08", "09", "0a", "0b", "0c"]:
        out.append(Case(f"pv5 results {k}", f"/api/v1/users/{st}/page_views/query/{qid(k)}/results", "admin"))
        out.append(Case(f"pv5 batch results {k}", f"/api/v1/users/page_views/query/{qid(k)}/results", "admin"))
    for bad in ["nope", qid("01").upper()]:
        out.append(Case(f"pv5 results bad {bad}", f"/api/v1/users/{st}/page_views/query/{bad}/results", "admin"))
        out.append(Case(f"pv5 batch results bad {bad}", f"/api/v1/users/page_views/query/{bad}/results", "admin"))
        out.append(Case(f"pv5 poll bad {bad}", f"/api/v1/users/{st}/page_views/query/{bad}", "admin"))
        out.append(Case(f"pv5 batch poll bad {bad}", f"/api/v1/users/page_views/query/{bad}", "admin"))
    out.append(Case("pv5 batch poll", f"/api/v1/users/page_views/query/{qid('01')}", "admin", write=True))
    # write cases reset redis: the request-cost throttle would 403 the tail
    for c in out:
        c.write = True
    return out


SETS["pv5"] = pv5
