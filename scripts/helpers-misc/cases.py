"""Gate 1 cases for helpers-misc. Each set takes the seed's JSON."""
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


def deleted(s):
    """`get_context` on a deleted course: `@token` is only an InstAccess
    token, so sessions and API access tokens both get `Course.active`."""
    out = []
    api = {
        "courses users": "/api/v1/courses/{c}/users",
        "pacing blackout_dates": "/api/v1/courses/{c}/blackout_dates",
        "pages index": "/api/v1/courses/{c}/pages",
        "modules index": "/api/v1/courses/{c}/modules",
        "grading_periods": "/api/v1/courses/{c}/grading_periods",
        "features": "/api/v1/courses/{c}/features",
        "groups": "/api/v1/courses/{c}/groups",
        "outcome_alignments": "/api/v1/courses/{c}/outcome_alignments?student_id=1",
        "ai_experiences": "/api/v1/courses/{c}/ai_experiences",
        "smartsearch": "/api/v1/courses/{c}/smartsearch?q=foo",
    }
    for name, tpl in api.items():
        for course in ("gone", "live"):
            path = tpl.format(c=s[course])
            for t in ("admin", "teacher", "student"):
                out.append(Case(f"{name} {course} token {t}", path, token=t))
            out.append(Case(f"{name} {course} session teacher", path, who="teacher"))
        out.append(Case(f"{name} gone logged out", tpl.format(c=s["gone"])))
    for t in ("admin", "teacher"):
        out.append(Case(f"group pages gone token {t}", f"/api/v1/groups/{s['gone_group']}/pages", token=t))
    out.append(Case("group pages gone session admin", f"/api/v1/groups/{s['gone_group']}/pages", who="admin"))
    for who in ("admin", "teacher", None):
        out.append(Case(f"wiki redirect gone {who}", f"/courses/{s['gone']}/wiki/foo-page", who=who, accept=HTML))
        out.append(Case(f"wiki revisions redirect gone {who}", f"/courses/{s['gone']}/wiki/foo-page/revisions", who=who, accept=HTML))
        out.append(Case(f"entry show gone {who}", f"/courses/{s['gone']}/discussion_entries/{s['gone_entry']}", who=who, accept=HTML))
        out.append(Case(f"sis_publish gone {who}", f"/courses/{s['gone']}/details/sis_publish", who=who))
    out.append(Case("wiki redirect live admin", f"/courses/{s['live']}/wiki/nope", who="admin", accept=HTML))
    return out


SETS = {"deleted": deleted}


def gp_create(s):
    """`grading_periods_allow_submittable_create?` on the assignments API."""
    out = []
    closed, open_ = "2026-02-10T12:00:00Z", "2026-05-10T12:00:00Z"
    for course in ("term_course", "own_course"):
        path = f"/api/v1/courses/{s[course]}/assignments"
        def w(name, who, body):
            out.append(Case(f"{course} {name} {who}", path, who=who, method="POST", json_body={"assignment": body}, write=True))
        w("closed due_at", "teacher", {"name": "A", "due_at": closed, "points_possible": 10})
        w("open due_at", "teacher", {"name": "A", "due_at": open_, "points_possible": 10, "published": True})
        w("closed due_at", "admin", {"name": "A", "due_at": closed, "points_possible": 10, "published": True})
        w("no due_at", "teacher", {"name": "A", "points_possible": 10})
        w("closed not_graded", "teacher", {"name": "A", "due_at": closed, "submission_types": "not_graded"})
        w("closed [not_graded]", "teacher", {"name": "A", "due_at": closed, "submission_types": ["not_graded"]})
        w("closed only_visible false", "teacher", {"name": "A", "due_at": closed, "only_visible_to_overrides": False})
        w("closed only_visible true", "teacher", {"name": "A", "due_at": closed, "only_visible_to_overrides": True})
        w("closed bad types", "teacher", {"name": "A", "due_at": closed, "submission_types": ["bogus"]})
        w("closed", "s1", {"name": "A", "due_at": closed})
        w("closed", "outsider", {"name": "A", "due_at": closed})
    return out


SETS["gp_create"] = gp_create


def gp_groups(s):
    """Assignment groups and the web create on a course with grading periods
    (g1 holds an assignment due in the closed period)."""
    c = s["term_course"]
    out = []
    def w(name, who, method, path, body=None, form=None):
        out.append(Case(f"{name} {who}", path, who=who, method=method, json_body=body, form=form, write=True))
    for who in ("teacher", "admin"):
        w("api update g1 weight", who, "PUT", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}", {"group_weight": 50})
        w("api destroy g1", who, "DELETE", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}")
        w("web destroy g1", who, "DELETE", f"/courses/{c}/assignment_groups/{s['g1']}")
        w("reorder closed into g2", who, "POST", f"/courses/{c}/assignment_groups/{s['g2']}/reorder",
          form={"order": f"{s['closed_asg']},{s['open_asg']}"})
    w("api update g1 name", "teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}", {"name": "Renamed"})
    w("api update g1 rules", "teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}", {"rules": {"drop_lowest": 1}})
    w("api update g2 weight", "teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{s['g2']}", {"group_weight": 50})
    w("api destroy g2", "teacher", "DELETE", f"/api/v1/courses/{c}/assignment_groups/{s['g2']}")
    w("api destroy g3", "teacher", "DELETE", f"/api/v1/courses/{c}/assignment_groups/{s['g3']}")
    w("web destroy g2", "teacher", "DELETE", f"/courses/{c}/assignment_groups/{s['g2']}")
    w("reorder open into g1", "teacher", "POST", f"/courses/{c}/assignment_groups/{s['g1']}/reorder",
      form={"order": f"{s['open_asg']},{s['closed_asg']}"})
    w("reorder open into g3", "teacher", "POST", f"/courses/{c}/assignment_groups/{s['g3']}/reorder", form={"order": str(s["open_asg"])})
    w("web update g1 weight", "teacher", "PUT", f"/courses/{c}/assignment_groups/{s['g1']}",
      form={"assignment_group[name]": "G1x", "assignment_group[group_weight]": "40"})
    w("api update g1 weight", "s1", "PUT", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}", {"group_weight": 50})
    w("api destroy g1", None, "DELETE", f"/api/v1/courses/{c}/assignment_groups/{s['g1']}")
    for who, due in (("teacher", "2026-02-11T12:00:00Z"), ("teacher", "2026-05-11T12:00:00Z"), ("admin", "2026-02-11T12:00:00Z")):
        w(f"web create due {due[:10]}", who, "POST", f"/courses/{c}/assignments",
          form={"assignment[title]": "Web A", "assignment[due_at]": due, "assignment[points_possible]": "5"})
    return out


SETS["gp_groups"] = gp_groups


URLS = ["example.com/a?b=1", "  http://example.com  ", "", "ftp://example.com", "http://exa mple.com",
        "//example.com:0080/x", "www.example.com:8080/x", "http:example.com", "http://example.com/?q=a b",
        "/relative", "HTTPS://Example.com/%41"]


def url(s):
    """`validates_as_url :url` on module items (API and web create/update)."""
    c, m, link = s["course"], s["module"], s["link"]
    out = []
    def w(name, who, method, path, body=None, form=None):
        out.append(Case(f"{name} {who}", path, who=who, method=method, json_body=body, form=form, write=True))
    for i, u in enumerate(URLS):
        w(f"api create {i} {u!r}", "teacher", "POST", f"/api/v1/courses/{c}/modules/{m}/items",
          {"module_item": {"type": "ExternalUrl", "external_url": u, "title": "L"}})
        w(f"api update {i} {u!r}", "teacher", "PUT", f"/api/v1/courses/{c}/modules/{m}/items/{link}",
          {"module_item": {"external_url": u}})
        w(f"web add {i} {u!r}", "teacher", "POST", f"/courses/{c}/modules/{m}/items",
          form={"item[type]": "external_url", "item[url]": u, "item[title]": "L"})
        w(f"web update {i} {u!r}", "teacher", "PUT", f"/courses/{c}/modules/items/{link}",
          form={"content_tag[url]": u})
    w("api create tool bad url", "teacher", "POST", f"/api/v1/courses/{c}/modules/{m}/items",
      {"module_item": {"type": "ExternalTool", "external_url": "ftp://x", "title": "T"}})
    w("api create bad url at position", "teacher", "POST", f"/api/v1/courses/{c}/modules/{m}/items",
      {"module_item": {"type": "ExternalUrl", "external_url": "ftp://x", "title": "L", "position": 1}})
    w("api bulk mixed", "teacher", "POST", f"/api/v1/courses/{c}/modules/{m}/items",
      {"module_items": [{"type": "ExternalUrl", "external_url": "ftp://x", "title": "A"},
                        {"type": "ExternalUrl", "external_url": "example.org", "title": "B"},
                        {"type": "ExternalUrl", "external_url": "", "title": "C"}]})
    w("api update bad url published", "teacher", "PUT", f"/api/v1/courses/{c}/modules/{m}/items/{link}",
      {"module_item": {"external_url": "ftp://x", "published": True}})
    w("api update bad url and title", "teacher", "PUT", f"/api/v1/courses/{c}/modules/{m}/items/{link}",
      {"module_item": {"external_url": "ftp://x", "title": "New"}})
    w("api create bad url", "s1", "POST", f"/api/v1/courses/{c}/modules/{m}/items",
      {"module_item": {"type": "ExternalUrl", "external_url": "ftp://x", "title": "L"}})
    w("web add bad url", "s1", "POST", f"/courses/{c}/modules/{m}/items",
      form={"item[type]": "external_url", "item[url]": "ftp://x", "item[title]": "L"})
    w("api update bad url", None, "PUT", f"/api/v1/courses/{c}/modules/{m}/items/{link}",
      {"module_item": {"external_url": "ftp://x"}})
    return out


SETS["url"] = url
