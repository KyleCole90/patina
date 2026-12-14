"""Gate 1 cases for w25 discussions (slot 9)."""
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
    upload: tuple = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def destroy(s):
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    return [
        Case("destroy graded plain", f"{api}/{s['graded']}", "teacher", "DELETE", write=True),
        Case("destroy graded rubric", f"{api}/{s['graded_rubric']}", "teacher", "DELETE", write=True),
        Case("destroy graded quiz", f"{api}/{s['graded_quiz']}", "teacher", "DELETE", write=True),
        Case("destroy graded student", f"{api}/{s['graded']}", "s1", "DELETE", write=True),
        Case("destroy graded logged out", f"{api}/{s['graded']}", None, "DELETE", write=True),
        Case("assignment destroy graded", f"/api/v1/courses/{s['course']}/assignments/{s['graded_asg']}", "teacher", "DELETE", write=True),
        Case("assignment destroy rubric", f"/api/v1/courses/{s['course']}/assignments/{s['graded_rubric_asg']}", "teacher", "DELETE", write=True),
        Case("assignment destroy quiz", f"/api/v1/courses/{s['course']}/assignments/{s['graded_quiz_asg']}", "teacher", "DELETE", write=True),
        Case("entry destroy graded", f"{api}/{s['ge_topic']}/entries/{s['ge_entry']}", "teacher", "DELETE", write=True),
        Case("entry destroy cp root", f"{api}/{s['cp_topic']}/entries/{s['cp_root']}", "teacher", "DELETE", write=True),
        Case("entry destroy cp reply", f"{api}/{s['cp_topic']}/entries/{s['cp_reply']}", "teacher", "DELETE", write=True),
        Case("entry destroy cp student", f"{api}/{s['cp_topic']}/entries/{s['cp_reply']}", "s2", "DELETE", write=True),
        Case("method override put", f"{api}/{s['plain']}", "teacher", "POST", write=True,
             form={"_method": "PUT", "title": "Renamed"}),
        Case("method override delete", f"{api}/{s['plain']}", "teacher", "POST", write=True,
             form={"_method": "DELETE"}),
        Case("method param on get", f"{api}/{s['plain']}?_method=delete", "teacher"),
        Case("method param json put", f"{api}/{s['plain']}", "teacher", "PUT", write=True,
             json_body={"_method": "DELETE", "title": "Json"}),
        Case("method post entries", f"{api}/{s['plain']}/entries", "s1", "POST", write=True,
             form={"_method": "POST", "message": "<p>x</p>"}),
    ]


def pages(s):
    c = s["course"]
    api = f"/api/v1/courses/{c}"
    cases = [
        Case("show rubric topic teacher", f"/courses/{c}/discussion_topics/{s['graded_rubric']}", "teacher", accept=HTML),
        Case("show rubric topic student", f"/courses/{c}/discussion_topics/{s['graded_rubric']}", "s1", accept=HTML),
        Case("show plain graded enhanced", f"/courses/{c}/discussion_topics/{s['ge_topic']}", "teacher", accept=HTML),
        Case("outsider referer course", f"/courses/{c}/discussion_topics/{s['plain']}", "outsider", accept=HTML,
             headers={"Referer": f"http://localhost/courses/{c}/pages/x"}),
        Case("outsider referer other", f"/courses/{c}/discussion_topics/{s['plain']}", "outsider", accept=HTML,
             headers={"Referer": "http://localhost/about"}),
    ]
    for k in ["svg", "frameset", "css", "deep", "deep500", "deep800", "deep1000"]:
        cases.append(Case(f"a11y scan {k}", f"{api}/announcements/{s['ann_' + k]}/accessibility/scan", "teacher", "POST", write=True))
    return cases


SETS = {"destroy": destroy, "pages": pages}
