"""Gate 1 cases for w22-quizzes. Each set takes the seed's JSON."""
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
WHO = ("t", "s", "o", None)


def ams(s):
    c, q = s["ams"], s["amsq"]
    out = []
    for who in WHO:
        out.append(Case(f"index {who}", f"/courses/{c}/quizzes", who=who, accept=HTML))
        out.append(Case(f"show {who}", f"/courses/{c}/quizzes/{q}", who=who, accept=HTML))
    out.append(Case("show missing quiz t", f"/courses/{c}/quizzes/999999", who="t", accept=HTML))
    out.append(Case("show deleted-id s", f"/courses/{c}/quizzes/0", who="s", accept=HTML))
    return out


def rubrics(s):
    c = s["er"]
    out = []
    for who in ("t", "s"):
        for k in ("erq", "erq2", "erp"):
            out.append(Case(f"show {k} {who}", f"/courses/{c}/quizzes/{s[k]}", who=who, accept=HTML))
    return out


DESTROY_ROWS = ("SELECT id, workflow_state FROM content_tags ORDER BY id; "
                "SELECT id, workflow_state FROM quizzes ORDER BY id; "
                "SELECT id, workflow_state FROM assignments ORDER BY id")


def destroy(s):
    c = s["d"]
    out = []
    for k in ("dprac", "dgr", "dsub", "dcr", "dlti"):
        out.append(Case(f"api delete {k}", f"/api/v1/courses/{c}/quizzes/{s[k]}", who="t", method="DELETE",
                        write=True, rows=DESTROY_ROWS))
        out.append(Case(f"web delete {k}", f"/courses/{c}/quizzes/{s[k]}", who="t", method="DELETE",
                        accept=HTML, form={"_method": "DELETE"}, write=True, rows=DESTROY_ROWS))
    out.append(Case("web delete dprac json", f"/courses/{c}/quizzes/{s['dprac']}.json", who="t", method="DELETE",
                    write=True, rows=DESTROY_ROWS))
    out.append(Case("api delete dprac s", f"/api/v1/courses/{c}/quizzes/{s['dprac']}", who="s", method="DELETE",
                    write=True, rows=DESTROY_ROWS))
    return out


def graded(s):
    c, q, qs = s["g"], s["gq"], s["gs"]
    rows = "SELECT id, workflow_state, submission_data FROM quiz_submissions ORDER BY id; SELECT count(*) FROM quiz_submission_snapshots"
    return [
        Case("api complete graded data", f"/api/v1/courses/{c}/quizzes/{q}/submissions/{qs}/complete", who="s",
             method="POST", json_body={"attempt": s["gs_att"], "validation_token": s["gs_tok"]}, write=True, rows=rows),
        Case("show graded data s", f"/courses/{c}/quizzes/{q}", who="s", accept=HTML, write=True, rows=rows),
        Case("api submissions graded data s", f"/api/v1/courses/{c}/quizzes/{q}/submissions", who="s", write=True,
             rows=rows),
    ]


def respoff(s):
    """The Respondus plugin off: the middleware passes through to Rails' router."""
    body = '<?xml version="1.0"?><env:Envelope xmlns:env="http://schemas.xmlsoap.org/soap/envelope/"><env:Body/></env:Envelope>'
    out = []
    for who in ("t", None):
        for m in ("GET", "POST"):
            out.append(Case(f"{m} soap {who}", "/api/respondus/soap", who=who, method=m, accept=HTML,
                            headers={"Content-Type": "text/xml"} if m == "POST" else {}))
        out.append(Case(f"POST soap xml {who}", "/api/respondus/soap", who=who, method="POST", accept="text/xml",
                        headers={"Content-Type": "text/xml; charset=utf-8"}, form=None))
    out.append(Case("GET soap xhr", "/api/respondus/soap", who="t",
                    headers={"X-Requested-With": "XMLHttpRequest"}))
    return out


def polls(s):
    p, ai = s["poll"], s["ai"]
    out = []
    for raw in (str(p), "abc", f"{p}abc", "%20" + str(p), f"0~{p}", f"1~{p}", "-1", "99999999999999999999", "0"):
        out.append(Case(f"poll show {raw}", f"/api/v1/polls/{raw}", who="t"))
        out.append(Case(f"poll choices {raw}", f"/api/v1/polls/{raw}/poll_choices", who="t"))
        out.append(Case(f"poll sessions {raw}", f"/api/v1/polls/{raw}/poll_sessions", who="t"))
    for raw in ("abc", f"{p}x"):
        out.append(Case(f"poll session create course {raw}", f"/api/v1/polls/{p}/poll_sessions", who="t", method="POST",
                        json_body={"poll_sessions": [{"course_id": raw}]}, write=True,
                        rows="SELECT count(*) FROM polling_poll_sessions"))
    for raw in (str(ai), f"sis_course_id:{s['ai_sis']}", "abc", f"{ai}abc", "sis_course_id:nope"):
        out.append(Case(f"ai index {raw}", f"/api/v1/courses/{raw}/ai_experiences", who="t"))
        out.append(Case(f"ai index json {raw}", f"/courses/{raw}/ai_experiences", who="t"))
        out.append(Case(f"ai index html {raw}", f"/courses/{raw}/ai_experiences", who="t", accept=HTML))
    return out


def take(s):
    c, q = s["tk"], s["tq"]
    rows = f"SELECT quiz_data FROM quiz_submissions WHERE quiz_id = {q}"
    return [
        Case("api start s", f"/api/v1/courses/{c}/quizzes/{q}/submissions", who="s", method="POST", json_body={},
             write=True, rows=rows),
        Case("web take s", f"/courses/{c}/quizzes/{q}/take", who="s", method="POST", accept=HTML, form={},
             write=True, rows=rows),
        Case("preview t", f"/courses/{c}/quizzes/{q}/take?preview=1", who="t", method="POST", accept=HTML, form={},
             write=True, rows=f"SELECT quiz_data FROM quiz_submissions WHERE quiz_id = {q} AND user_id IS NULL"),
    ]


SETS = {"polls": polls, "respoff": respoff, "ams": ams, "rubrics": rubrics, "destroy": destroy, "graded": graded, "take": take}
SETS["all"] = lambda s: polls(s) + respoff(s) + ams(s) + rubrics(s) + destroy(s) + graded(s) + take(s)
