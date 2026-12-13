"""Gate 1 cases for w24 lti-quizzes-pages (slot 4)."""
import json
import pathlib
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    # (Rails' tool statement, the tied ids, SQL for the id picked, tables it shows in)
    pick: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def take(s):
    c = s["qc"]
    out = []
    for key in ("fib", "dd", "bad"):
        q = s[key]
        rows = f"SELECT quiz_data FROM quiz_submissions WHERE quiz_id = {q}"
        out += [
            Case(f"{key} web take", f"/courses/{c}/quizzes/{q}/take", "s", "POST", HTML, form={}, write=True, rows=rows),
            Case(f"{key} api start", f"/api/v1/courses/{c}/quizzes/{q}/submissions", "s", "POST", json_body={},
                 write=True, rows=rows),
            Case(f"{key} preview", f"/courses/{c}/quizzes/{q}/take?preview=1", "t", "POST", HTML, form={}, write=True),
        ]
    return out


def paced(s):
    base = f"/api/v1/courses/{s['pc']}/quizzes/{s['pq']}"
    return [
        Case("paced destroy api", base, "t", "DELETE", write=True),
        Case("paced destroy web", f"/courses/{s['pc']}/quizzes/{s['pq']}", "t", "DELETE", write=True),
        Case("paced destroy student", base, "s", "DELETE", write=True),
    ]


def ties(s):
    bearer = {"Authorization": "Bearer " + s["tok"]}
    li = {"scoreMaximum": 10, "label": "tie item", "resourceId": "r1",
          "https://canvas.instructure.com/lti/submission_type": {"type": "external_tool",
                                                                 "external_tool_url": "https://tie.example/legacy"}}
    mig = {"scoreMaximum": 10, "label": "second", "resourceLinkId": s["mig_uuid"]}
    return [
        Case("line item migrates the assignment", f"/api/lti/courses/{s['lc']}/line_items", None, "POST",
             "application/vnd.ims.lis.v2.lineitem+json", headers=bearer, json_body=mig, write=True),
        Case("install over url ties", f"/api/v1/courses/{s['tc']}/external_tools", "admin", "POST",
             json_body={"client_id": str(s["dk"])}, write=True,
             pick=lambda s: (s["tc_sql"], s["legacy"],
                             "SELECT substring(results from ':tool_id: ([0-9]+)') FROM progresses ORDER BY id DESC LIMIT 1",
                             ("progresses",))),
        Case("install over domain ties", f"/api/v1/courses/{s['dom']}/external_tools", "admin", "POST",
             json_body={"client_id": str(s["dk"])}, write=True,
             pick=lambda s: (s["dom_sql"], s["dom_legacy"],
                             "SELECT substring(results from ':tool_id: ([0-9]+)') FROM progresses ORDER BY id DESC LIMIT 1",
                             ("progresses",))),
        Case("line item over ties", f"/api/lti/courses/{s['lc']}/line_items", None, "POST",
             "application/vnd.ims.lis.v2.lineitem+json", headers=bearer, json_body=li, write=True,
             pick=lambda s: (s["lc_sql"], s["lc_legacy"],
                             f"SELECT ct.content_id FROM content_tags ct JOIN assignments a ON ct.context_type = 'Assignment' "
                             f"AND ct.context_id = a.id WHERE a.context_id = {s['lc']} ORDER BY ct.id DESC LIMIT 1",
                             ("content_tags",))),
    ]


def upgrade(s):
    return [
        Case("install migrates 1.1 content", f"/api/v1/courses/{s['uc']}/external_tools", "admin", "POST",
             json_body={"client_id": str(s["dk"])}, write=True),
        Case("install upgrade student", f"/api/v1/courses/{s['uc']}/external_tools", "s", "POST",
             json_body={"client_id": str(s["dk"])}, write=True),
        Case("install upgrade logged out", f"/api/v1/courses/{s['uc']}/external_tools", None, "POST",
             json_body={"client_id": str(s["dk"])}, write=True),
    ]


def jwk(s):
    bearer = {"Authorization": "Bearer " + s["jk_tok"]}
    path = "/api/lti/developer_key/update_public_jwk"
    return [
        Case("jwk rewrites oidc url", path, None, "PUT", headers=bearer,
             json_body={"developer_key": {"public_jwk": s["jwk"]}}, write=True),
    ]


FIXTURE = json.loads((pathlib.Path(__file__).resolve().parents[3] / "spec/fixtures/lti/tool_proxy.json").read_text())


def rereg(s):
    path = f"/api/lti/courses/{s['rc']}/tool_proxy"
    tcp = f"http://www.example.com/api/lti/courses/{s['rc']}/tool_consumer_profile"
    bearer = {"Authorization": "Bearer " + s["proxy_tok"]}
    ack = {"VND-IMS-CONFIRM-URL": "https://test.invalid/ack"}
    return [
        Case("rereg course valid", path, None, "POST", headers={**bearer, **ack},
             json_body=dict(FIXTURE, tool_consumer_profile=tcp), write=True),
        Case("rereg course profile mismatch", path, None, "POST", headers={**bearer, **ack}, json_body=FIXTURE, write=True),
        Case("rereg course bad secret", path, None, "POST", headers={**bearer, **ack},
             json_body=dict(FIXTURE, tool_consumer_profile=tcp, security_contract={}), write=True),
        Case("rereg course no auth", path, None, "POST", headers=ack, json_body=FIXTURE, write=True),
        Case("create course no registration", path, None, "POST", headers=bearer, json_body=FIXTURE, write=True),
        Case("rereg deleted course", f"/api/lti/courses/0/tool_proxy", None, "POST", headers={**bearer, **ack},
             json_body=FIXTURE, write=True),
    ]


def names(s):
    base = f"/api/v1/courses/{s['ld']}/lti_apps/launch_definitions?placements[]=course_navigation"
    return [
        Case("launch names all", base + "&per_page=20", "t"),
        Case("launch names page", base + "&per_page=3", "t"),
        Case("launch names student", base + "&per_page=3", "s"),
    ]


SETS = {"take": take, "paced": paced, "ties": ties, "jwk": jwk, "rereg": rereg, "names": names, "upgrade": upgrade}
SETS["all"] = lambda s: take(s) + paced(s) + ties(s) + jwk(s) + rereg(s) + names(s) + upgrade(s)
