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
