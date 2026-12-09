"""Gate 1 cases for w20 discussions (slot 12), seeded by seed.rb."""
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


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def proxied(s):
    c, c2, g = s["course"], s["course2"], s["group"]
    out = []
    # module lock deep check (progressions created and evaluated)
    for who in ("s1", "s2", "teacher"):
        out += [
            Case(f"topic module lock {who}", f"/courses/{c}/discussion_topics/{s['topic']}", who, accept=HTML, write=True),
            Case(f"page module lock {who}", f"/courses/{c}/pages/{s['page']}", who, accept=HTML, write=True),
        ]
    out.append(Case("page module lock api s1", f"/api/v1/courses/{c}/pages/{s['page']}", "s1", write=True))
    # front page, Pages tab hidden / not enrolled / logged out
    for who in ("s1", "teacher", "outsider", None):
        out.append(Case(f"front_page hidden tab {who}", f"/courses/{c2}/wiki", who, accept=HTML, write=True))
    # account group pages
    for who in ("s1", "outsider", None):
        out += [
            Case(f"group show {who}", f"/groups/{g}/pages/ponies", who, accept=HTML, write=True),
            Case(f"group index {who}", f"/groups/{g}/pages", who, accept=HTML, write=True),
            Case(f"group front_page {who}", f"/groups/{g}/wiki", who, accept=HTML, write=True),
            Case(f"group revisions {who}", f"/groups/{g}/pages/ponies/revisions", who, accept=HTML, write=True),
            Case(f"group edit {who}", f"/groups/{g}/pages/ponies/edit", who, accept=HTML, write=True),
            Case(f"group locked page {who}", f"/groups/{g}/pages/later", who, accept=HTML, write=True),
        ]
    # a group id with a leading zero (`api_find`), echoed into TITLE_AVAILABILITY_PATH
    for path in ("pages/ponies", "pages", "wiki", "pages/ponies/revisions", "pages/ponies/edit"):
        out.append(Case(f"group 0-id {path}", f"/groups/0{g}/{path}", "s1", accept=HTML, write=True))
    # horizon block content editor (ContentServiceClient disabled)
    hz = {"X-Canvas-Test-Domain-Root-Account": str(s["hz_root"])}
    hc = s["hz_course"]
    out += [
        Case("hz show ref", f"/api/v1/courses/{hc}/pages/show-page", "hz_teacher", headers=hz),
        Case("hz index", f"/api/v1/courses/{hc}/pages?include[]=body", "hz_teacher", headers=hz),
        Case("hz create", f"/api/v1/courses/{hc}/pages", "hz_teacher", "POST", headers=hz, write=True,
             form={"wiki_page[title]": "horizon page", "wiki_page[body]": "<p>b</p>",
                   "wiki_page[block_editor_data][blocks]": "x"}),
        Case("hz update", f"/api/v1/courses/{hc}/pages/no-ref-page", "hz_teacher", "PUT", headers=hz, write=True,
             form={"wiki_page[body]": "<p>new</p>", "wiki_page[block_editor_data][blocks]": "x"}),
    ]
    # versioned attachment associations
    out += [
        Case("aa update add", f"/api/v1/courses/{c}/pages/{s['aa_page']}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": s["added_html"]}),
        Case("aa update remove", f"/api/v1/courses/{c}/pages/{s['aa_page']}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": "<p>none</p>"}),
        Case("aa update title", f"/api/v1/courses/{c}/pages/{s['aa_page']}", "teacher", "PUT", write=True,
             form={"wiki_page[title]": "Placeholder 2"}),
        Case("aa create", f"/api/v1/courses/{c}/pages", "teacher", "POST", write=True,
             form={"wiki_page[title]": "Pläcëhöldër", "wiki_page[body]": s["base_html"]}),
        Case("aa update s1", f"/api/v1/courses/{c}/pages/{s['aa_page']}", "s1", "PUT", write=True,
             form={"wiki_page[body]": s["added_html"]}),
    ]
    # wiki_pages#create has no action
    for who in ("teacher", None):
        out += [
            Case(f"create course page html {who}", f"/courses/{c}/pages", who, "POST", accept=HTML, write=True,
                 form={"wiki_page[title]": "x"}),
            Case(f"create group page {who}", f"/groups/{g}/pages", who, "POST", write=True, form={"title": "x"}),
        ]
    return out


def tz(s):
    c, t, cg, ct = s["course"], s["tz_topic"], s["cgroup"], s["cg_topic"]
    out = [
        Case("tz create", f"/api/v1/courses/{c}/discussion_topics", "tz_teacher", "POST", write=True,
             form={"title": "zoned", "message": "<p>z</p>", "published": "true"}),
        Case("tz create dates", f"/api/v1/courses/{c}/discussion_topics", "tz_teacher", "POST", write=True,
             form={"title": "zoned 2", "message": "<p>z</p>", "published": "true",
                   "delayed_post_at": "2026-12-01T12:00:00-07:00", "lock_at": "2027-01-01T06:59:59Z"}),
        Case("tz update", f"/api/v1/courses/{c}/discussion_topics/{t}", "tz_teacher", "PUT", write=True,
             form={"title": "tz topic 2", "message": "<p>tz 2</p>"}),
        Case("tz update dates", f"/api/v1/courses/{c}/discussion_topics/{t}", "tz_teacher", "PUT", write=True,
             form={"delayed_post_at": "2026-12-01T12:00:00Z"}),
        Case("tz duplicate", f"/api/v1/courses/{c}/discussion_topics/{t}/duplicate", "tz_teacher", "POST", write=True),
        Case("utc create", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "utc", "message": "<p>u</p>", "published": "true"}),
        Case("utc update", f"/api/v1/courses/{c}/discussion_topics/{t}", "teacher", "PUT", write=True,
             form={"title": "tz topic 3"}),
        Case("tz group create", f"/api/v1/groups/{cg}/discussion_topics", "tz_s", "POST", write=True,
             form={"title": "g2", "message": "<p>g2</p>"}),
    ]
    for who in ("tz_s", "s1"):
        out += [
            Case(f"tz group index {who}", f"/groups/{cg}/discussion_topics", who, accept=HTML, write=True),
            Case(f"tz group show {who}", f"/groups/{cg}/discussion_topics/{ct}", who, accept=HTML, write=True),
            Case(f"tz group edit {who}", f"/groups/{cg}/discussion_topics/{ct}/edit", who, accept=HTML, write=True),
            Case(f"tz group new {who}", f"/groups/{cg}/discussion_topics/new", who, accept=HTML, write=True),
        ]
    return out


SETS = {"proxied": proxied, "tz": tz}
