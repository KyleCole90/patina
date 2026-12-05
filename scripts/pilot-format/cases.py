"""Gate 1 cases for pilot-format: every route whose `(.:format)` handling
changed. Each route is a path template; `{x}` slots marked inner get dotted
ids (Rails' routing 404), and the last slot, where the route has one, gets
`.html`, `.xml`, an unknown suffix, `.json` and a malformed one.

Users: admin, student (s1), outsider, logged out; teacher on the baseline.
Write-mode cases (full DB diff before/after each side) are the `.html` last
segment ones Rust now serves, plus one admin `.html` inner case per route."""
import os
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


JSON = "application/json, text/javascript, */*; q=0.01"
USERS = ["admin", "s1", "outsider", None]
INNER_ALL = [".html", ".json", ".xml", ".foo"]


def routes(s):
    """(template, inner slots, last slot or None, accept)."""
    v = dict(c=s["course"], a=s["asg_open"], g=s["group"], q=s["q_open"], t=s["topic"], gt=s["grp_topic"],
             u=s["s1_id"], sec=s["section"], qb=s["qb"], aqb=s["aqb"], r=s["root"], rub=s["rubric"],
             arub=s["arub"], gp=s["gpage"], item=s["t_plain"], o=s["outcome"])
    R = [
        # assignments
        ("/courses/{c}/assignments", ["c"], None),
        ("/courses/{c}/assignments/{a}/moderate", ["c", "a"], None),
        ("/courses/{c}/assignments/{a}/peer_reviews", ["c", "a"], None),
        ("/courses/{c}/assignments/{a}", ["c"], "a"),
        ("/courses/{c}/assignments/new", ["c"], None),
        ("/courses/{c}/assignments/{a}/edit", ["c", "a"], None),
        ("/courses/{c}/assignments/syllabus", ["c"], None),
        ("/courses/{c}/assignments/{a}/rubric", ["c", "a"], None),
        ("/assignments/{a}", [], "a"),
        ("/assignments/{a}", [], None, JSON),
        # courses
        ("/courses/{c}/statistics", ["c"], None),
        ("/courses/{c}/statistics.json", ["c"], None),
        ("/courses/{c}/copy", ["c"], None),
        ("/courses/{c}/users/{u}", ["c"], "u"),
        ("/groups/{g}/user_services", ["g"], None),
        ("/courses/{c}", [], "c"),
        ("/courses/{c}/settings", ["c"], None),
        ("/courses/{c}/details", ["c"], None),
        # enrollments
        ("/courses/{c}/sections/{sec}", ["c"], "sec"),
        ("/accounts/{r}/terms", ["r"], None),
        # gradebook
        ("/courses/{c}/grades", ["c"], None),
        ("/courses/{c}/grades/{u}", ["c"], "u"),
        ("/courses/{c}/gradebook", ["c"], None),
        ("/courses/{c}/gradebook/history", ["c"], None),
        ("/courses/{c}/gradebook_uploads/new", ["c"], None),
        ("/courses/{c}/gradebook_upload", ["c"], None),
        ("/courses/{c}/gradebook_uploads/7", ["c"], "LAST"),
        ("/courses/{c}/gradebook/blank_submission", ["c"], None),
        # grading config
        ("/courses/{c}/grading_standards", ["c"], None),
        ("/accounts/{r}/grading_settings", ["r"], None),
        ("/courses/{c}/grading_schemes", ["c"], None, JSON),
        # outcomes and rubrics
        ("/courses/{c}/outcomes", ["c"], None),
        ("/courses/{c}/outcomes/{o}", ["c"], None),
        ("/courses/{c}/outcomes/users/{u}", ["c"], "u"),
        ("/users/{u}/outcomes", ["u"], None),
        ("/courses/{c}/rubrics", ["c"], None),
        ("/courses/{c}/rubrics/{rub}", ["c"], "rub"),
        ("/accounts/{r}/rubrics", ["r"], None),
        ("/accounts/{r}/rubrics/{arub}", ["r"], "arub"),
        ("/users/{u}/rubrics", ["u"], None),
        # wiki pages (page ids keep their dots)
        ("/groups/{g}/pages", ["g"], None),
        ("/groups/{g}/pages/{gp}", ["g"], None),
        ("/groups/{g}/pages/a.b", ["g"], None),
        ("/groups/{g}/new_page", ["g"], None),
        ("/groups/{g}/wiki", ["g"], None),
        ("/groups/{g}/pages/{gp}/revisions", ["g"], None),
        ("/groups/{g}/pages/a.b/revisions", [], None),
        ("/courses/{c}/new_page", ["c"], None),
        # discussions
        ("/courses/{c}/discussion_topics/new", ["c"], None),
        ("/courses/{c}/discussion_topics/{t}/edit", ["c", "t"], None),
        ("/groups/{g}/discussion_topics/new", ["g"], None),
        ("/groups/{g}/discussion_topics/{gt}/edit", ["g", "gt"], None),
        ("/groups/{g}/discussion_topics/{gt}", ["g"], "gt"),
        ("/courses/{c}/discussion_topics/{t}", ["c"], "t"),
        ("/courses/{c}/discussion_topics/{t}/foo", ["c", "t"], None),
        ("/groups/{g}/discussion_topics/{gt}/foo", ["g", "gt"], None),
        ("/courses/{c}/announcements", ["c"], None),
        ("/groups/{g}/announcements", ["g"], None),
        ("/courses/{c}/discussion_topics", ["c"], None),
        ("/groups/{g}/discussion_topics", ["g"], None),
        # quizzes
        ("/courses/{c}/quizzes", ["c"], None),
        ("/courses/{c}/quizzes/{q}", ["c"], "q"),
        ("/courses/{c}/quizzes/{q}/edit", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/history", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/statistics", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/moderate", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/take", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/take/questions/1", ["c", "q"], "LAST"),
        ("/courses/{c}/quizzes/{q}/submission_versions", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/lockdown_browser_required", ["c"], None),
        ("/courses/{c}/quizzes/{q}/read_only", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/submission_html", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/submissions", ["c", "q"], None),
        ("/courses/{c}/quizzes/{q}/submissions/1/log", ["c", "q"], None),
        ("/courses/{c}/assignments/{a}/build", ["c", "a"], None),
        ("/courses/{c}/banks", ["c"], None),
        ("/accounts/{r}/banks", ["r"], None),
        ("/courses/{c}/question_banks", ["c"], None),
        ("/courses/{c}/question_banks", ["c"], None, JSON),
        ("/courses/{c}/question_banks/{qb}", ["c"], "qb"),
        ("/accounts/{r}/question_banks/{aqb}", ["r"], "aqb"),
        # groups
        ("/groups/{g}", [], "g"),
        ("/groups/{g}/users", ["g"], None),
        ("/courses/{c}/groups/{g}", ["c"], "g"),
        # modules, accessibility
        ("/courses/{c}/modules", ["c"], None),
        ("/courses/{c}/modules/items/{item}/choose", ["c", "item"], None),
        ("/accounts/{r}/accessibility", ["r"], None),
    ]
    for t, inner, last, *acc in R:
        yield t, v, inner, last, (acc[0] if acc else None)


def fill(t, v, slot=None, suffix=""):
    out = t
    for k, val in v.items():
        out = out.replace("{" + k + "}", f"{val}{suffix}" if k == slot else str(val))
    return out


def all_cases(s):
    out = []
    for t, v, inner, last, acc in routes(s):
        kw = {"accept": acc} if acc else {}
        base = fill(t, v)
        for w in USERS + ["teacher"]:
            out.append(Case(f"{base} {w}", base, w, **kw))
            if last and w in ("s1", "teacher"):
                # the write-mode twin of the `.html` cases, to tell their DB diffs from the port's
                out.append(Case(f"{base} {w}-write", base, w, write=True, **kw))
        for slot in inner:
            for suf in INNER_ALL:
                p = fill(t, v, slot, suf)
                who = USERS if suf == ".html" else ["admin", None]
                for w in who:
                    out.append(Case(f"{p} {w}", p, w, write=(suf == ".html" and w == "admin"), **kw))
        if last:
            for suf in [".html", ".xml", ".foo", ".json", ".x.y", ".xhtml"]:
                p = base + suf if last == "LAST" else fill(t, v, last, suf)
                if last != "LAST" and not t.endswith("{" + last + "}"):
                    continue
                for w in USERS + (["teacher"] if suf == ".html" else []):
                    out.append(Case(f"{p} {w}", p, w, write=(suf == ".html"), **kw))
    # review fixes: sibling routes, ignored ids, last-segment context ids,
    # missing records on JSON routes, and the XHR 400
    c, q, a, sec, r = s["course"], s["q_open"], s["asg_open"], s["section"], s["root"]
    extra = [f"/courses/{c}/assignments/{x}{suf}" for x in ("new", "syllabus") for suf in (".xml", ".json", ".foo")]
    extra += [f"/courses/{c}/quizzes/{q}{suf}/lockdown_browser_required" for suf in (".json", ".xml")]
    extra += [f"/accounts/{r}/grading_schemes/1/used_locations/{c}{suf}" for suf in ("", ".json", ".xml", ".html", ".x.y")]
    extra += [f"/courses/999/statistics.json", f"/courses/{c}/sections/999.json", f"/courses/999/sections/{sec}.json"]
    for p in extra:
        for w in USERS:
            out.append(Case(f"{p} {w}", p, w))
    xhr = {"X-Requested-With": "XMLHttpRequest"}
    for p in (f"/courses/{c}/assignments/{a}.xml", f"/assignments/{a}.xml"):
        for w in ("admin", "s1"):
            out.append(Case(f"{p} {w}-xhr", p, w, headers=xhr))
    return out


SETS = {"all": all_cases}
