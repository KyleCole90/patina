"""Run with w25-shell-dashboard/diff.py using CASES_DIR=this directory."""
from dataclasses import dataclass, field


NOW = "2026-12-09T12:00:00.000000Z"


@dataclass
class Case:
    name: str
    path: str
    who: str | None
    headers: dict = field(default_factory=dict)
    write: bool = False
    method: str = "GET"
    form = raw_body = gql = None


def dashboard(s):
    cases = []
    for who in ("teacher", "s1", "sub_admin", None):
        cases.append(Case(f"edit {who}", f"/appointment_groups/{s['ag']}/edit", who))
        cases.append(Case(f"sidebar {who}", "/dashboard-sidebar", who))
    for who in ("teacher", "s1", None):
        cases.append(Case(f"stream HTML {who}", "/dashboard/stream_items", who,
                          {"X-Requested-With": "XMLHttpRequest"}))
        for path in ("users/self/activity_stream", "users/self/activity_stream?asset_type=DiscussionTopic",
                     "users/self/todo", "planner_notes", "planner/items?start_date=2026-12-01&end_date=2026-12-31"):
            cases.append(Case(f"{path} {who}", f"/api/v1/{path}", who, {"Accept": "application/json"}))
    return cases


def pv4(s):
    user = s["s1"]
    cases = []
    for who in ("admin", "teacher", "s2", None):
        for action in ("history", "page_views"):
            cases.append(Case(f"{action} {who}", f"/api/v1/users/{user}/{action}", who, {"Accept": "application/json"}))
        cases.append(Case(f"CSV {who}", f"/users/{user}/page_views.csv", who, {"Accept": "text/csv"}))
    for query in ("per_page=1", "per_page=4", "per_page=5", "per_page=6", "per_page=7", "per_page=8",
                  "page=2", "per_page=1&page=bookmark:WyIyMDI2LTEyLTA4VDE0OjAxOjAxLjEyM1oiLCJwdjQtMDAxIl0",
                  "start_time=2026-12-01&end_time=2026-12-08"):
        cases.append(Case(query, f"/api/v1/users/{user}/page_views?{query}", "admin", {"Accept": "application/json"}))
    return cases


def writes(s):
    return [
        Case("repair assignment label", f"/api/v1/users/{s['s1']}/history", "admin",
             {"Accept": "application/json"}, write=True),
        Case("edit teacher", f"/appointment_groups/{s['ag']}/edit", "teacher", write=True),
        Case("edit student", f"/appointment_groups/{s['ag']}/edit", "s1", write=True),
        Case("sidebar", "/dashboard-sidebar", "teacher", write=True),
    ]


SETS = {"writes": writes, "dashboard": dashboard, "pv4": pv4}

def pages(s):
    cases = []
    for who, path in [
        ("admin","/accounts/1/terms"),("teacher","/courses/1/sections/1"),
        ("teacher","/courses/1/collaborations"),("teacher","/courses/1/question_banks"),
        ("s1","/courses/3/quizzes/1"),("s1","/courses/1/grades"),("s1","/courses/1/assignments/1"),
        ("s2","/courses/2/assignments"),("s2","/courses/2/grades"),
        ("teacher","/courses/1/settings"),("s1","/groups/1"),("admin","/accounts/1"),
        ("teacher","/calendar"),("s1","/courses/1/users"),(None,"/courses/1/assignments/1"),
    ]:
        cases.append(Case(f"{path} {who}", path, who))
    for path in ("/accounts/1/terms","/courses/1/sections/1","/courses/1/assignments"):
        cases += [Case(f"{path} json",path,"admin",{"Accept":"application/json"}), Case(f"{path} HEAD",path,"admin",method="HEAD")]
    return cases

def jose(s):
    import json, os
    out = []
    for key, token in json.load(open(os.environ["TOKENS"])).items():
        c = Case(key, "/api/v1/jwts/refresh", "s1", {"X-Canvas-Test-Rcs-Host":"rcs.example.com","Accept":"application/json","X-Canvas-Test-Forgery":"0"}, method="POST")
        c.form = {"jwt":token}
        out.append(c)
    return out
SETS.update(pages=pages,jose=jose)


def chrome(s):
    cases = []
    for who in ("s1", None):
        for query in ("", "?token=invalid"):
            cases.append(Case(f"forward {who} {query}", "/post_message_forwarding" + query, who))
        for path in ("/error_reports", "/api/v1/jwts/refresh"):
            case = Case(f"{path} {who}", path, who,
                        {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"}, method="POST")
            case.form = {"jwt": "bad"}
            case.write = path == "/error_reports"
            cases.append(case)
    return cases


SETS.update(chrome=chrome)


def broken(s):
    cases = []
    for who in ("teacher", "s1", None):
        for path in ("/courses/1/assignments/987654", "/courses/1/settings"):
            cases.append(Case(f"broken {who} {path}", path, who,
                              {"Referer": "http://www.example.com/courses/1/assignments/1"}))
    return cases


SETS.update(broken=broken)


def shards(s):
    out = []
    for who in ("admin", "s1", None):
        for url in ("clusters?per_page=5", "stuck/strands?job_shard=126", "stuck/singletons?job_shard=126"):
            out.append(Case(f"{who} {url}", "/api/v1/jobs2/" + url, who, {"Accept": "application/json"}))
    return out


def merges(s):
    out = []
    for who in ("admin", "s1", None):
        for url, method in (("26452/merge_into/26453", "PUT"), ("26453/split", "POST")):
            case = Case(f"{who} {url}", "/api/v1/users/" + url, who,
                        {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"}, method=method, write=True)
            case.form = {}
            out.append(case)
    return out


SETS.update(shards=shards, merges=merges)
