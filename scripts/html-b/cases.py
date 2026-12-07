"""Gate 1 cases for html-b (wave 19): api_user_content and user_content on
stored HTML the rewrite used to refuse (MathML, SVG, template, raw text,
`/courses/:id/` links, plain text), the quiz show and take pages, a
calendar description, topic messages past 64KB or with a NUL, and
CreateDiscussionEntry mentions. Seeded by seed.rb."""
import json, os, re
from dataclasses import dataclass, field

_d = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../graphql-discussions")
MUTATIONS = json.load(open(f"{_d}/docs_mutations.json"))
QUERIES = json.load(open(f"{_d}/docs.json"))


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


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
KINDS = ["math", "svg", "template", "raw", "home", "plain", "marks"]


def rewrite_cases(s):
    c = s["course"]
    out = []
    for k in KINDS:
        for who in ("teacher", "s1"):
            out += [
                Case(f"topic {k} {who}", f"/api/v1/courses/{c}/discussion_topics/{s['topics'][k]}", who),
                Case(f"page {k} {who}", f"/api/v1/courses/{c}/pages/{s['pages'][k]}", who),
                Case(f"assignment {k} {who}", f"/api/v1/courses/{c}/assignments/{s['asgs'][k]}", who),
                Case(f"quiz api {k} {who}", f"/api/v1/courses/{c}/quizzes/{s['quizzes'][k]}", who),
                Case(f"quiz show {k} {who}", f"/courses/{c}/quizzes/{s['quizzes'][k]}", who, accept=HTML, write=True),
                Case(f"quiz read_only {k} {who}", f"/courses/{c}/quizzes/{s['quizzes'][k]}/read_only", who, accept=HTML),
            ]
    for k in KINDS:
        out.append(Case(f"graphql topic {k}", "/api/graphql", "s1", "POST", accept="application/json",
                        headers={"X-Canvas-Test-Forgery": "0"},
                        json_body={"operationName": "GetDiscussionQuery", "query": QUERIES["GetDiscussionQuery_apollo"],
                                   "variables": {"discussionID": str(s["topics"][k]), "perPage": 50}}))
    out += [
        Case("quiz show outsider", f"/courses/{c}/quizzes/{s['quizzes']['math']}", "outsider", accept=HTML, write=True),
        Case("quiz show logged out", f"/courses/{c}/quizzes/{s['quizzes']['math']}", None, accept=HTML, write=True),
        Case("topic outsider", f"/api/v1/courses/{c}/discussion_topics/{s['topics']['math']}", "outsider"),
        Case("take s1", f"/courses/{c}/quizzes/{s['take']}/take", "s1", accept=HTML, write=True),
        Case("take teacher", f"/courses/{c}/quizzes/{s['take']}/take", "teacher", accept=HTML, write=True),
        Case("event teacher", f"/api/v1/calendar_events/{s['event']}", "teacher"),
        Case("event s1", f"/api/v1/calendar_events/{s['event']}", "s1"),
    ]
    return out


def message_cases(s):
    c = s["course"]
    out = []
    for k, msg in [
        ("70k", "<p>" + "a" * 70000 + "</p>"),
        ("70k multibyte", "<p>" + "é" * 40000 + "</p>"),
        ("nul", "<p>a\u0000b</p>"),
        ("nul verifier", '<p>a\u0000b</p><a href="/files/1/download?verifier=x">f\u0000</a>'),
        ("over limit", "<p>" + "a" * 512000 + "</p>"),
    ]:
        out.append(Case(f"topic create {k}", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST",
                        form={"title": k, "message": msg, "published": "true"}, write=True))
    out.append(Case("topic update 70k", f"/api/v1/courses/{c}/discussion_topics/{s['topics']['plain']}", "teacher", "PUT",
                    form={"message": "<p>" + "b" * 70000 + "</p>"}, write=True))
    out.append(Case("entry create 70k", f"/api/v1/courses/{c}/discussion_topics/{s['mention_topic']}/entries", "s1", "POST",
                    form={"message": "<p>" + "c" * 70000 + "</p>"}, write=True))
    out.append(Case("entry create 60k multibyte", f"/api/v1/courses/{c}/discussion_topics/{s['mention_topic']}/entries", "s1", "POST",
                    form={"message": "<p>" + "é" * 60000 + "</p>"}, write=True))
    return out


def mention_cases(s):
    doc = MUTATIONS["CreateDiscussionEntry_apollo"]
    op = re.search(r"(?:query|mutation)\s+(\w+)", doc).group(1)
    t = s["teacher_id"]
    out = []
    for k, msg in [
        ("one", f'<p><span class="mceNonEditable mention" data-mention="{t}">@Teacher One</span> hi</p>'),
        ("text", f'<p>data-mention="{s["s1_id"]}" in text <span data-mention=" {t}x">@t</span></p>'),
        ("odd", f'<p><span data-mention="1_{t}">a</span><span data-mention="abc">b</span><span data-mention="99999999999999999999">c</span></p>'),
        ("attr", f'<p title="data-mention=&quot;{t}&quot;">no mention</p>'),
    ]:
        for who in ("s1", "outsider"):
            out.append(Case(f"mention {k} {who}", "/api/graphql", who, "POST", accept="application/json",
                            headers={"X-Canvas-Test-Forgery": "0"},
                            json_body={"operationName": op, "query": doc,
                                       "variables": {"discussionTopicId": str(s["mention_topic"]), "message": msg}},
                            write=True))
    return out


SETS = {
    "rewrite": rewrite_cases,
    "messages": message_cases,
    "mentions": mention_cases,
    "all": lambda s: rewrite_cases(s) + message_cases(s) + mention_cases(s),
}
