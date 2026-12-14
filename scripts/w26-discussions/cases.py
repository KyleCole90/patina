"""Gate 1 cases for w26 discussions (slot 10)."""
import base64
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


def entries(s):
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    group = f"/api/v1/groups/{s['group']}/discussion_topics"
    def post(name, path, who="s1", **kwargs):
        return Case(name, path, who, "POST", write=True, form={"message": "New entry"}, **kwargs)
    return [
        post("first top level", f"{api}/{s['fresh']}/entries"),
        post("second reply", f"{api}/{s['fresh']}/entries/{s['first']}/replies"),
        post("existing checkpoints", f"{api}/{s['cp_topic']}/entries"),
        post("teacher", f"{api}/{s['fresh']}/entries", "teacher"),
        post("outsider", f"{api}/{s['fresh']}/entries", "outsider"),
        post("anonymous", f"{api}/{s['fresh']}/entries", None),
        post("group child", f"{group}/{s['child']}/entries"),
        post("group root", f"{api}/{s['group_root']}/entries"),
        post("with overrides", f"{api}/{s['differentiated']}/entries"),
        post("ordinary", f"{api}/{s['graded']}/entries", "s2"),
        post("image", f"{api}/{s['plain']}/entries", upload=("pixel.png", "image/png", base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="))),
        post("media", f"{api}/{s['plain']}/entries", upload=("clip.mp4", "video/mp4", b"sample video")),
    ]


def pages(s):
    c = s["course"]
    g = s["group"]
    def page(name, path, who=None):
        return Case(name, path, who, accept=HTML, write=True)
    return [
        page("public discussion", f"/courses/{s['public']}/discussion_topics/{s['public_topic']}"),
        page("public announcement", f"/courses/{s['public']}/discussion_topics/{s['public_ann']}"),
        page("private discussion", f"/courses/{c}/discussion_topics/{s['plain']}"),
        page("group child", f"/groups/{g}/discussion_topics/{s['child']}/edit", "teacher"),
        *[page(f"group graded {who}", f"/groups/{g}/discussion_topics/{s['standalone']}/edit", who)
          for who in ("teacher", "outsider", None)],
        *[page(f"overrides {who}", f"/courses/{c}/discussion_topics/{s['differentiated']}/edit", who)
          for who in ("teacher", "observer", "s1", None)],
        *[page(f"K5 {who}", f"/courses/{s['subject']}", who)
          for who in ("subject_teacher", "subject_student", "outsider", None)],
    ]


def summary(s):
    path = f"/api/v1/courses/{s['course']}/discussion_topics/{s['ge_topic']}/summaries"
    return [Case(f"summary {who}", path, who, "POST", write=True, json_body={"userInput": "Examples"})
            for who in ("teacher", "s1", None)]


def equations(s):
    path = f"/api/v1/courses/{s['course']}/discussion_topics/{s['plain']}/entries"
    expressions = [r"x^2+2x+1", r"\frac{a}{b}", r"\sqrt{x}", r"\int f(x)/g(x)",
                   r"\sum_{i=1}^n", r"\alpha + \beta", r"\unknown{x}", r"x^{", "x&lt;y",
                   r"\vec{x}", r"\hat{a}", r"\overline{AB}", r"\mathbb{N}", r"\mathrm{abc}",
                   r"\left\{x\right\}", r"\sin(x)+\cos(y)", r"\array{a&amp;b\\c&amp;d}", r"3.14",
                   r"ab^2", r"x_1^2", r"\left.x\right|", r"|x|", r"x\,y", r"x=-2"]
    message = "".join(f'<img class="equation_image" data-equation-content="{q}">' for q in expressions)
    return [Case(f"math {who}", path, who, "POST", write=True, form={"message": message})
            for who in ("s1", "outsider", None)]


SETS = {"entries": entries, "pages": pages, "summary": summary, "equations": equations}

def topics(s):
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    def create(name, who="teacher", **params):
        return Case(name, api, who, "POST", json_body={"title": "Created", "message": "Hello", **params}, write=True)
    def update(name, topic="graded", who="teacher", **params):
        return Case(name, f"{api}/{s[topic]}", who, "PUT", json_body=params, write=True)
    def duplicate(topic, who="teacher"):
        return Case(f"duplicate {topic} {who}", f"{api}/{s[topic]}/duplicate", who, "POST", write=True)
    graded = {"points_possible": 12, "set_assignment": True}
    due = "2026-06-10T05:00:00Z"
    start = "2026-06-01T05:00:00Z"
    lock = "2026-06-25T05:00:00Z"
    dates = dict(unlock_at=start, lock_at=lock)
    return [
        create("graded", assignment=graded),
        create("delayed graded", assignment=graded, delayed_post_at=start, lock_at=lock),
        create("availability", assignment=dict(graded, **dates, due_at=due), delayed_post_at=start, lock_at=lock),
        create("graded group", assignment=graded, group_category_id=s["category"]),
        create("assignment group", assignment=dict(graded, group_category_id=s["category"])),
        create("graded section", assignment=graded, specific_sections=str(s["section"])),
        create("assignment anonymous", None, assignment=graded),
        create("assignment student", "s1", assignment=graded),
        create("assignment invalid", assignment=dict(graded, points_possible=-10)),
        create("bad attachment", assignment=graded, attachment="bad"),
        create("long attachment", attachment="x"*1025),
        update("student", who="s1", assignment=graded),
        update("add assignment", "plain", assignment=graded),
        update("add dates", "plain", assignment=graded, delayed_post_at=start, lock_at=lock),
        update("add section", "plain", assignment=graded, specific_sections=str(s["section"])),
        update("add group", "plain", assignment=dict(graded, group_category_id=s["category"])),
        update("bad group", "plain", assignment=dict(graded, group_category_id="foo")),
        update("empty group", "plain", assignment=dict(graded, group_category_id="")),
        update("blocked group", assignment=dict(graded, group_category_id=s["category"])),
        update("group points", "group_root", assignment=graded),
        update("remove grouped", "group_root", assignment={"set_assignment":False}),
        update("remove with dates", assignment={"set_assignment":False}, **dates),
        update("update dates", assignment=graded, **dates),
        update("update sections", assignment=graded, specific_sections=str(s["section"])),
        update("invalid points", assignment=dict(graded, points_possible=-10)),
        update("bad dates", assignment=dict(graded, due_at=start, unlock_at=lock)),
        update("bad attachment", attachment="bad"),
        update("lock", locked=True, assignment=graded),
        update("checkpoint lock", "cp_topic", locked=True),
        *[duplicate(t) for t in ("graded", "graded_rubric", "group_root", "cp_topic", "differentiated")],
        duplicate("graded", "s1"), duplicate("graded", None),
    ]

SETS["topics"] = topics
SETS["baseline"] = lambda s: pages(s) + equations(s) + topics(s)

def extra(s):
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    group = f"/api/v1/groups/{s['group']}/discussion_topics"
    def create(name, path=api, **params):
        return Case(name, path, "teacher", "POST", json_body={"title": "Published", "message": "<p>hello</p>", "published": True, **params}, write=True)
    def update(name, topic, **params):
        return Case(name, f"{api}/{s[topic]}", "teacher", "PUT", json_body=params, write=True)
    assignment = dict(set_assignment=True, points_possible=5)
    return [
        update("remove attachment", "with_file", remove_attachment=True),
        update("restore old assignment", "restore", assignment=assignment),
        update("lock before due", "due", locked=True, assignment=assignment),
        create("graded broadcast", assignment=assignment),
        create("grouped broadcast", group_category_id=s["category"]),
        create("group announcement", group, is_announcement=True),
        create("group discussion", group),
        update("publish broadcast", "draft", published=True),
        *[Case("link "+name, f"{api}/{s['plain']}/entries", "s1", "POST", write=True, form={"message": f'<a href="{url}">{name}</a>'})
          for name,url in [("shard",f"/courses/{s['course']}/files/0~{s['file']}"),("slash",f"/courses/{s['course']}/files/{s['file']}/"),("user","http://john@www.example.com/files/9999"),("relative","//www.example.com/files/9999"),("other","urn:files/files/123"),("escape",f"/courses/{s['course']}/external_tools/retrieve?url=%FF")]],
    ]
SETS["extra"] = extra
