"""Gate 1 cases for the w18 grafts: the 406 pages (page_views, audit_events,
eportfolios#public_feed, groups#new, discussion_topics#show) and the
`ApiRouteSet::V1` ids on the grading_config API. Each route runs as admin,
teacher, student (s1), outsider and logged out; the discussion and write
cases diff the whole DB."""
from dataclasses import dataclass, field

BROWSER = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}
USERS = ["admin", "teacher", "s1", "outsider", None]


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = BROWSER
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


def each(out, path, users=USERS, tag="", **kw):
    for w in users:
        out.append(Case(f"{path} {w}{tag}", path, w, **kw))


def extras(s):
    out = []
    def ew(path, users=USERS, tag="", **kw):
        each(out, path, users, tag, write=True, **kw)
    c, r, a, u, sub = s["course"], s["root"], s["asg_open"], s["s1_id"], s["sub"]
    # page_views#index as HTML: `respond_to` has json and csv only
    p = f"/users/{u}/page_views"
    ew(p)
    ew(p, ["admin"], "-xhr-html", accept="text/html", headers=XHR)
    ew(p, ["admin"], "-html-only", accept="text/html")
    ew(p, ["admin"], "-no-accept", accept="")
    # submissions#audit_events: `respond_to { format.json }`
    p = f"/courses/{c}/assignments/{a}/submissions/{sub}/audit_events"
    ew(p)
    ew(p, ["admin"], "-no-accept", accept="")
    ew(p, ["admin"], "-xhr", accept="", headers=XHR)
    ew(p, ["admin"], "-all", accept="*/*")
    ew(p, ["admin"], "-json", accept=JSON)
    ew(f"/courses/{c}/assignments/{a}/submissions/999999/audit_events", ["admin"])
    # eportfolios#public_feed: `format.atom` only, the format required
    for ep, q in ((s["ep"], ""), (s["ep_priv"], ""), (s["ep_priv"], "?verifier=nope")):
        for suf in ("", ".atom", ".json", ".html", ".xml", ".foo", ".x.y", ".txt"):
            ew(f"/feeds/eportfolios/{ep}{suf}{q}", ["s1", None])
    ew(f"/feeds/eportfolios/999999.json", ["s1", None])
    ew(f"/feeds/eportfolios/{s['ep']}.json", [None], "-xhr", headers=XHR)
    # groups#new: no view, so `MissingExactTemplate` for a browser GET
    for p in (f"/courses/{c}/groups/new", f"/accounts/{r}/groups/new"):
        ew(p)
        ew(p, ["admin"], "-xhr", headers=XHR)
        ew(p, ["admin"], "-all", accept="*/*")
        ew(p, ["admin"], "-html-only", accept="text/html")
    return out


def discussions(s):
    out = []
    c, g, t, gt, ann = s["course"], s["group"], s["topic"], s["grp_topic"], s["topic_ann"]
    for base, users in ((f"/courses/{c}/discussion_topics/{t}", USERS), (f"/courses/{c}/discussion_topics/{ann}", ["s1", "teacher"]),
                        (f"/groups/{g}/discussion_topics/{gt}", ["admin", "s1", "outsider", None])):
        for suf in (".json", ".xml", ".foo", ".rss", ".txt"):
            each(out, base + suf, users, write=True)
        each(out, base + ".json", ["s1"], "-xhr", headers=XHR, write=True)
        each(out, base + ".json", ["s1"], "-json", accept=JSON, write=True)
        each(out, base, ["s1"], write=True)
    each(out, f"/courses/{c}/discussion_topics/999999.json", ["s1"])
    return out


def api_ids(s):
    out = []
    c, r, gs, a_gs = s["course"], s["root"], s["gs"], s["a_gs"]
    c_gp, a_gp, c_set, a_set = s["c_gp"], s["a_gp"], s["c_set"], s["a_set"]
    sufs = ("", ".json", ".json.json", ".xml", ".", ".x.y")
    for suf in sufs:
        each(out, f"/api/v1/courses/{c}/grading_periods/{c_gp}{suf}", ["admin", "s1", None], accept=JSON)
        each(out, f"/api/v1/courses/{c}/grading_standards/{gs}{suf}", ["admin", "s1"], accept=JSON)
        each(out, f"/api/v1/accounts/{r}/grading_standards/{a_gs}{suf}", ["admin", "s1"], accept=JSON)
    each(out, f"/api/v1/courses/{c}/grading_periods/{c_gp}abc", ["admin"], accept=JSON)
    # writes: the final id with a format, and the set id before `/grading_periods`
    for suf in ("", ".json", ".json.json", ".xml"):
        each(out, f"/api/v1/courses/{c}/grading_standards/{gs}{suf}", ["admin"], "-put", method="PUT",
             accept=JSON, form={"grading_scheme_entry[][name]": "A", "grading_scheme_entry[][value]": "50", "title": "New"}, write=True)
        each(out, f"/api/v1/courses/{c}/grading_standards/{gs}{suf}", ["admin"], "-delete", method="DELETE", accept=JSON, write=True)
        each(out, f"/api/v1/courses/{c}/grading_periods/{c_gp}{suf}", ["admin"], "-put", method="PUT", accept=JSON,
             form={"grading_periods[][title]": "Renamed"}, write=True)
        each(out, f"/api/v1/courses/{c}/grading_periods/{c_gp}{suf}", ["admin"], "-delete", method="DELETE", accept=JSON, write=True)
        each(out, f"/api/v1/accounts/{r}/grading_periods/{a_gp}{suf}", ["admin"], "-delete", method="DELETE", accept=JSON, write=True)
        each(out, f"/api/v1/accounts/{r}/grading_period_sets/{a_set}{suf}", ["admin"], "-patch", method="PATCH", accept=JSON,
             form={"grading_period_set[title]": "Renamed"}, write=True)
        each(out, f"/api/v1/accounts/{r}/grading_period_sets/{a_set}{suf}", ["admin"], "-delete", method="DELETE", accept=JSON, write=True)
        each(out, f"/api/v1/grading_period_sets/{a_set}{suf}/grading_periods/batch_update", ["admin"], "-patch", method="PATCH",
             accept=JSON, form={"grading_periods[][id]": str(a_gp), "grading_periods[][title]": "B"}, write=True)
    return out


SETS = {
    "extras": extras,
    "discussions": discussions,
    "api_ids": api_ids,
    "all": lambda s: extras(s) + discussions(s) + api_ids(s),
}
