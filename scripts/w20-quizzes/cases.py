"""Gate 1 cases for w20-quizzes. Each set takes the seed's JSON."""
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
QS_ROWS = "SELECT id, workflow_state, score, kept_score, attempt, finished_at FROM quiz_submissions ORDER BY id"


def no_action(s):
    """Routes whose controller has no such action: the router's 404 page."""
    c, q, qs = s["c"], s["ldb"], s["ldq"]
    log = f"/courses/{c}/quizzes/{q}/submissions/{qs}/log"
    paths = [
        ("GET", f"/courses/{c}/quizzes/{q}/submissions/{qs}/edit"),
        ("DELETE", f"/courses/{c}/quizzes/{q}/submissions/{qs}"),
        ("POST", log), ("POST", log + "/a/b"), ("PUT", log + "/5"), ("PATCH", log + "/a/5"),
        ("DELETE", log + "/5"),
        ("GET", f"/courses/{c}/question_banks/{s['cb']}/edit"),
        ("GET", f"/accounts/{s['root']}/question_banks/{s['ab']}/edit"),
        ("GET", f"/api/v1/quiz_submissions/{s['lq']}/questions/{s['lq_qid']}"),
    ]
    out = []
    for m, p in paths:
        for who in ("t_p", None):
            out.append(Case(f"{m} {p.split('/', 3)[-1]} {who}", p, who=who and who[:-2], method=m, accept=HTML))
    out.append(Case("t log glob index", log + "/5/edit", who="t", accept=HTML))
    out.append(Case("s log glob index", log + "/5", who="s", accept=HTML))
    return out


def banks(s):
    c, root = s["c"], s["root"]
    out = []
    idx = "/api/v1/question_banks"
    for who in ("t", "s", "o", "a", None):
        out.append(Case(f"index course {who}", f"{idx}?context_type=Course&context_id={c}", who=who))
        out.append(Case(f"index account {who}", f"{idx}?context_type=Account&context_id={root}", who=who))
        out.append(Case(f"show course bank {who}", f"{idx}/{s['cb']}", who=who))
        out.append(Case(f"show account bank {who}", f"{idx}/{s['ab']}", who=who))
        out.append(Case(f"questions course bank {who}", f"{idx}/{s['cb']}/questions", who=who))
    out += [
        Case("index count", f"{idx}.json?context_type=Course&context_id={c}&include_question_count=0", who="t"),
        Case("index no params", idx, who="t"),
        Case("index blank id", f"{idx}?context_type=Course&context_id=+", who="t"),
        Case("index bad type", f"{idx}?context_type=User&context_id={c}", who="t"),
        Case("index missing course", f"{idx}?context_type=Course&context_id={c + 99999}", who="t"),
        Case("index abc course", f"{idx}?context_type=Course&context_id=abc", who="t"),
        Case("index missing course anon", f"{idx}?context_type=Course&context_id={c + 99999}"),
        Case("show count json", f"{idx}/{s['cb']}.json?include_question_count=1", who="t"),
        Case("show deleted", f"{idx}/{s['db']}", who="t"),
        Case("show missing", f"{idx}/{s['cb'] + 99999}", who="t"),
        Case("show abc", f"{idx}/abc", who="t"),
        Case("questions page 2", f"{idx}/{s['cb']}/questions?per_page=2&page=2", who="t"),
        Case("questions page 1 of 2", f"{idx}/{s['cb']}/questions.json?per_page=2&foo=bar", who="t"),
        Case("questions past end", f"{idx}/{s['cb']}/questions?page=9", who="t"),
        Case("questions plain_html", f"{idx}/{s['cb']}/questions?include[]=plain_html", who="t"),
        Case("questions account bank admin", f"{idx}/{s['ab']}/questions", who="a"),
        Case("questions missing", f"{idx}/{s['cb'] + 99999}/questions", who="t"),
    ]
    # the web `question_banks#questions` (`find_bank`)
    X = {"X-Requested-With": "XMLHttpRequest"}
    web = f"/courses/{c}/question_banks"
    for name, bank, qp, who in [
        ("own", s["cb"], "", "t"), ("deleted", s["db"], "", "t"), ("deleted inherited", s["db"], "?inherited=1", "t"),
        ("missing", s["cb"] + 99999, "", "t"), ("missing inherited", s["cb"] + 99999, "?inherited=1", "t"),
        ("account bank", s["ab"], "", "t"), ("account bank inherited", s["ab"], "?inherited=1", "t"),
        ("account bank inherited student", s["ab"], "?inherited=1", "s"), ("bookmarked outsider", s["cb"], "", "o"),
        ("own student", s["cb"], "", "s"),
    ]:
        out.append(Case(f"web questions {name}", f"{web}/{bank}/questions{qp}", who=who, headers=X))
    for name, bank, who in [("own", s["cb"], "t"), ("missing", s["cb"] + 99999, "t"), ("other context", s["ab"], "t"),
                            ("abc", "abc", "t"), ("missing student", s["cb"] + 99999, "s")]:
        out.append(Case(f"web show {name}", f"{web}/{bank}", who=who, accept=HTML))
    out.append(Case("web show account course bank", f"/accounts/{root}/question_banks/{s['cb']}", who="a", accept=HTML))
    acct = f"/accounts/{root}/question_banks"
    out.append(Case("web questions account self inherited", f"{acct}/{s['ab']}/questions?inherited=1", who="a", headers=X))
    out.append(Case("web questions account course bank", f"{acct}/{s['cb']}/questions?inherited=1", who="a", headers=X))
    out.append(Case("web questions account deleted inherited", f"{acct}/{s['db']}/questions?inherited=1", who="a", headers=X))
    return out


def reads(s):
    c = s["c"]
    q = f"/courses/{c}/quizzes"
    out = []
    for who in ("t", "s"):
        out.append(Case(f"show lockdown {who}", f"{q}/{s['ldb']}", who=who, accept=HTML))
        out.append(Case(f"api quiz lockdown {who}", f"/api/v1/courses/{c}/quizzes/{s['ldb']}", who=who))
    for who in ("t", "s"):
        out.append(Case(f"index overdue submission {who}", q, who=who, accept=HTML))
    out.append(Case("show viewing refresh_ldb s", f"{q}/{s['ldb']}?viewing=1&refresh_ldb=1", who="s", accept=HTML))
    out.append(Case("history viewing s", f"{q}/{s['ldb']}/history?viewing=1", who="s", accept=HTML))
    out.append(Case("edit lockdown t", f"{q}/{s['ldb']}/edit", who="t", accept=HTML))
    out.append(Case("history lockdown s", f"{q}/{s['ldb']}/history", who="s", accept=HTML))
    qsq = f"/api/v1/quiz_submissions/{s['lq']}/questions"
    out.append(Case("qs questions links s", qsq, who="s"))
    out.append(Case("qs questions links include quiz_question s", qsq + "?include[]=quiz_question", who="s"))
    out.append(Case("qs questions links plain_html s", qsq + "?include[]=plain_html&include[]=quiz_question", who="s"))
    out.append(Case("qs questions links t", qsq, who="t"))
    return out


def writes(s):
    c = s["c"]
    q = f"/courses/{c}/quizzes"
    api = f"/api/v1/courses/{c}/quizzes"
    W = dict(write=True, rows=QS_ROWS)
    out = [
        Case("submit trailing slash", f"{q}/{s['linkq']}/submissions/", who="s", method="POST", accept=HTML,
             form={"attempt": "1", "validation_token": s["lq_tok"], f"question_{s['lq_qid']}": "101"}, **W),
        Case("submit ip denied", f"{q}/{s['ipq']}/submissions", who="s", method="POST", accept=HTML,
             form={"attempt": "1", "validation_token": s["iq_tok"]}, **W),
        Case("submit ip denied preview t", f"{q}/{s['ipq']}/submissions?preview=1", who="t", method="POST", accept=HTML,
             form={"attempt": "1"}, **W),
        Case("submit ip ok", f"{q}/{s['ipok']}/submissions", who="s", method="POST", accept=HTML,
             form={"attempt": "1", "validation_token": s["okq_tok"]}, **W),
        Case("backup ip denied", f"{q}/{s['ipq']}/submissions/backup", who="s", method="PUT",
             form={"validation_token": s["iq_tok"], f"question_{s['iq_qid']}": "101"}, **W),
        Case("record_answer ip denied", f"{q}/{s['ipq']}/submissions/{s['iq']}/record_answer", who="s", method="POST",
             accept=HTML, form={"validation_token": s["iq_tok"], f"question_{s['iq_qid']}": "101"}, **W),
        Case("backup ip ok", f"{q}/{s['ipok']}/submissions/backup", who="s", method="PUT",
             form={"validation_token": s["okq_tok"]}, **W),
        Case("api complete ip denied", f"{api}/{s['ipq']}/submissions/{s['iq']}/complete", who="s", method="POST",
             json_body={"attempt": 1, "validation_token": s["iq_tok"]}, **W),
        Case("api create ip denied", f"{api}/{s['ipq2']}/submissions", who="s", method="POST", json_body={}, **W),
        Case("api answer ip denied", f"/api/v1/quiz_submissions/{s['iq']}/questions", who="s", method="POST",
             json_body={"attempt": 1, "validation_token": s["iq_tok"], "quiz_questions": [{"id": s["iq_qid"], "answer": 101}]}, **W),
        Case("api flag ip denied", f"/api/v1/quiz_submissions/{s['iq']}/questions/{s['iq_qid']}/flag", who="s", method="PUT",
             json_body={"attempt": 1, "validation_token": s["iq_tok"]}, **W),
        Case("api answer links", f"/api/v1/quiz_submissions/{s['lq']}/questions", who="s", method="POST",
             json_body={"attempt": 1, "validation_token": s["lq_tok"], "quiz_questions": [{"id": s["lq_qid"], "answer": 101}]}, **W),
        Case("api flag links", f"/api/v1/quiz_submissions/{s['lq']}/questions/{s['lq_qid']}/flag", who="s", method="PUT",
             json_body={"attempt": 1, "validation_token": s["lq_tok"]}, **W),
        Case("history overdue s", f"{q}/{s['hist']}/history", who="s", accept=HTML, **W),
        Case("history overdue t", f"{q}/{s['hist']}/history?quiz_submission_id={s['hq']}", who="t", accept=HTML, **W),
        Case("grade_by_ids several", f"{api}/{s['hist']}/outstanding_quiz_submissions", who="t", method="POST",
             json_body={"quiz_submission_ids": [s["hq2"], s["hq"]]}, **W),
        Case("take POST lockdown s", f"{q}/{s['ldb']}/take", who="s", method="POST", accept=HTML, form={}, **W),
    ]
    return out


SETS = {"no_action": no_action, "banks": banks, "reads": reads, "writes": writes,
        "all": lambda s: no_action(s) + banks(s) + reads(s) + writes(s)}
