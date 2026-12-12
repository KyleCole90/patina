"""Gate 1 cases for w22 pages-k5 (slot 16)."""
import urllib.parse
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
MF = "/api/v1/microfrontends/release_tag_override"
GOOD = "https://assets.instructure.com/canvas-career/v1/"


def mf(s):
    q = lambda qs: f"{MF}?{qs}"
    g = urllib.parse.quote(GOOD, safe="")
    return [
        Case("mf create hash", q(f"override[canvas_career_learner]={g}"), "teacher"),
        Case("mf create blank only", q("override[canvas_career_learner]="), "teacher"),
        Case("mf create no override", MF, "teacher"),
        Case("mf create list of pairs", q(f"override[][]=canvas_career_learner&override[][]={g}"), "teacher"),
        Case("mf create list of strings", q("override[]=canvas_career_learner&override[]=x"), "teacher"),
        Case("mf create list bad app", q(f"override[]=nope"), "teacher"),
        Case("mf create hash url", q("override[canvas_career_learner][a]=1"), "teacher"),
        Case("mf create bad host", q("override[canvas_career_learner]=https%3A%2F%2Fevil.com%2Fx"), "teacher"),
        Case("mf create bad url", q("override[canvas_career_learner]=http%3A%2F%2F%5B"), "teacher"),
        Case("mf create string override", q("override=x"), "teacher"),
        Case("mf create unsupported app", q(f"override[nope]={g}"), "teacher"),
        Case("mf create json number url", MF, "teacher", json_body={"override": {"canvas_career_learner": 5}}),
        Case("mf create json false url", MF, "teacher", json_body={"override": {"canvas_career_learner": False}}),
        Case("mf create json true url", MF, "teacher", json_body={"override": {"canvas_career_learner": True}}),
        Case("mf create json pairs", MF, "teacher", json_body={"override": [["canvas_career_learner", GOOD]]}),
        Case("mf create logged out", q(f"override[canvas_career_learner]={g}")),
        Case("mf destroy", MF, "teacher", "DELETE"),
        Case("mf destroy post", MF, "teacher", "POST"),
        Case("mf destroy referer", MF, "teacher", "DELETE", headers={"Referer": "http://www.example.com/courses"}),
    ]


def snippet(s):
    out = []
    for k, v in s["snip"].items():
        out.append(Case(f"object_snippet {k}", "/object_snippet", None, "POST", accept=HTML,
                        form={"object_data": v["d"], "s": v["s"]}))
    out.append(Case("object_snippet bad sig", "/object_snippet", None, "POST", accept=HTML,
                    form={"object_data": s["snip"]["plain"]["d"], "s": "nope"}))
    return out


def devkeys(s):
    r2, sub = s["root2"], s["sub"]
    return [
        Case("devkeys other root site admin", f"/accounts/{r2}/developer_keys", "sadmin", accept=HTML),
        Case("devkeys subaccount site admin", f"/accounts/{sub}/developer_keys", "sadmin", accept=HTML),
        Case("devkeys missing site admin", "/accounts/987654/developer_keys", "sadmin", accept=HTML),
        Case("devkeys other root root admin", f"/accounts/{r2}/developer_keys", "radmin", accept=HTML),
        Case("devkeys other root teacher", f"/accounts/{r2}/developer_keys", "teacher", accept=HTML),
        Case("devkeys own root admin", f"/accounts/{s['root']}/developer_keys", "radmin", accept=HTML),
        Case("devkeys own root site admin", f"/accounts/{s['root']}/developer_keys", "sadmin", accept=HTML),
    ]


def undelete(s):
    c, g = s["course"], s["group"]
    return [
        Case("undelete course teacher denver", f"/courses/{c}/undelete", "teacher", accept=HTML),
        Case("undelete course student", f"/courses/{c}/undelete", "s1", accept=HTML),
        Case("undelete group teacher", f"/groups/{g}/undelete", "teacher", accept=HTML),
        Case("group roster_user zones teacher", f"/groups/{g}/users/{s['kid']}", "teacher", accept=HTML),
        Case("group roster_user zones student", f"/groups/{g}/users/{s['kid']}", "s1", accept=HTML),
        Case("course usage denver teacher", f"/courses/{c}/users/{s['kid']}/usage", "teacher", accept=HTML),
        Case("course usage json teacher", f"/courses/{c}/users/{s['kid']}/usage.json", "teacher"),
        Case("undelete course root admin", f"/courses/{c}/undelete", "radmin", accept=HTML),
    ]


def k5(s):
    sj, hr = s["subj"], s["homeroom"]
    return [
        Case("k5 subject teacher", f"/courses/{sj}", "k5t", accept=HTML),
        Case("k5 subject student", f"/courses/{sj}", "k5s", accept=HTML),
        Case("k5 subject admin", f"/courses/{sj}", "radmin", accept=HTML),
        Case("k5 homeroom teacher", f"/courses/{hr}", "k5t", accept=HTML),
        Case("k5 homeroom student", f"/courses/{hr}", "k5s", accept=HTML),
    ]


def pages(s):
    c, h, d, g = s["course"], s["hidden"], s["del_course"], s["group"]
    return [
        Case("pages index logged out", f"/api/v1/courses/{c}/pages"),
        Case("pages show logged out", f"/api/v1/courses/{c}/pages/plain-page"),
        Case("pages front logged out", f"/api/v1/courses/{c}/front_page"),
        Case("pages index deleted course logged out", f"/api/v1/courses/{d}/pages"),
        Case("pages index missing course logged out", "/api/v1/courses/987654/pages"),
        Case("pages index sis course logged out", "/api/v1/courses/sis_course_id:nope/pages"),
        Case("pages index group logged out", f"/api/v1/groups/{g}/pages"),
        Case("pages index missing group logged out", "/api/v1/groups/987654/pages"),
        Case("pages revisions logged out", f"/api/v1/courses/{c}/pages/plain-page/revisions"),
        Case("pages index hidden tab student", f"/api/v1/courses/{h}/pages", "s1"),
        Case("pages show hidden tab student", f"/api/v1/courses/{h}/pages/secret", "s1"),
        Case("pages show page_id overflow", f"/api/v1/courses/{c}/pages/page_id:99999999999999999999999", "teacher"),
        Case("pages html index hidden tab", f"/courses/{h}/pages", "s1", accept=HTML),
        Case("pages html show page_id overflow", f"/courses/{c}/pages/page_id:00099999999999999999999", "teacher", accept=HTML),
    ] + [
        Case(f"pages {p} {cid} {who}", f"/api/v1/courses/{cid}/{p}", who)
        for who in ("teacher", "s1")
        for cid in ("%20" + str(c), "sis_course_id:SIS1", f"{c}%20")
        for p in ("pages", "pages/plain-page", "front_page", "pages/plain-page/revisions", "pages/plain-page/revisions/latest")
    ] + [
        Case("pages index sis hidden tab student", f"/api/v1/courses/%20{h}/pages", "s1"),
        Case("pages update be attrs string", f"/api/v1/courses/{c}/pages/plain-page", "teacher", "PUT", write=True,
             form={"wiki_page[title]": "Renamed", "wiki_page[block_editor_attributes]": "x"}),
    ]


def wiki(s):
    c, x = s["course"], s["xcourse"]
    return [
        Case("wiki show alignments teacher", f"/courses/{c}/pages/plain-page", "teacher", accept=HTML),
        Case("wiki show alignments student", f"/courses/{c}/pages/plain-page", "s1", accept=HTML),
        Case("wiki front page alignments teacher", f"/courses/{c}/wiki", "teacher", accept=HTML),
        Case("wiki new bce student double render", f"/courses/{s['bce']}/pages/new", "s1", accept=HTML),
        Case("wiki new bce teacher", f"/courses/{s['bce']}/pages/new", "teacher", accept=HTML),
        Case("wiki show invalid utf8 titleize", f"/courses/{c}/pages/%25FFab?titleize=0", "teacher", accept=HTML),
        Case("wiki edit invalid utf8 titleize", f"/courses/{c}/pages/%25FFab/edit?titleize=0", "teacher", accept=HTML),
        Case("wiki show cross root teacher", f"/courses/{x}/pages/cross-page", "teacher", accept=HTML),
        Case("wiki revisions redirect missing", f"/courses/{c}/wiki/Nope%20Page/revisions", "teacher", accept=HTML),
        Case("wiki revisions redirect missing rev", f"/courses/{c}/wiki/x.pdf/revisions/3", "s1", accept=HTML),
        Case("wiki revisions redirect titleize", f"/courses/{c}/wiki/Ab%2520c/revisions?titleize=0", "teacher", accept=HTML),
        Case("wiki revisions redirect group missing", f"/groups/{s['group']}/wiki/caf%C3%A9/revisions", "s1", accept=HTML),
        Case("wiki revisions redirect existing", f"/courses/{c}/wiki/plain-page/revisions", "teacher", accept=HTML),
    ]


RCS = {"X-Canvas-Test-Rcs-Host": "http://rce.example.com"}


def jwts(s):
    out = [Case(f"jwts refresh {k}", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, form={"jwt": v})
           for k, v in s["jwts"].items()]
    out += [Case(f"jwts refresh {k} admin", "/api/v1/jwts/refresh", "radmin", "POST", headers=RCS, form={"jwt": v})
            for k, v in s["jwts"].items() if k.startswith("autopilot")]
    out += [Case(f"jwts refresh radmin {k}", "/api/v1/jwts/refresh", "radmin", "POST", headers=RCS, form={"jwt": v})
            for k, v in s["radmin_jwts"].items()]
    out += [
        Case("jwts refresh json number", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, json_body={"jwt": 5}),
        Case("jwts refresh json true", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, json_body={"jwt": True}),
        Case("jwts refresh json list", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, json_body={"jwt": ["a"]}),
        Case("jwts refresh hash", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, form={"jwt[a]": "1"}),
        *[Case(f"jwts refresh {k} bearer {b}", "/api/v1/jwts/refresh", None, "POST",
               headers={**RCS, "Authorization": f"Bearer {t}"}, form={"jwt": v})
          for k, v in s["other_jwts"].items() for b, t in s["bearers"].items()],
        *[Case(f"jwts refresh {k} session {w}", "/api/v1/jwts/refresh", w, "POST", headers=RCS, form={"jwt": v})
          for k, v in s["other_jwts"].items() for w in ("teacher", "radmin")],
        Case("jwts refresh missing", "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, form={}),
    ]
    return out


SETS = {
    "jwts": jwts,
    "wiki": wiki,
    "mf": mf,
    "snippet": snippet,
    "devkeys": devkeys,
    "undelete": undelete,
    "k5": k5,
    "pages": pages,
}
def comments(s):
    ep = f"/eportfolios/{s['ep']}/entries"
    closed, opened, cm = f"{ep}/{s['ep_closed']}/comments", f"{ep}/{s['ep_open']}/comments", s["ep_comment"]
    return [
        Case("comment create closed html", closed, "teacher", "POST", accept=HTML, write=True, form={"page_comment[message]": "x"}),
        Case("comment create closed json", closed, "teacher", "POST", write=True, form={"page_comment[message]": "x"},
             headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("comment create missing param html", opened, "teacher", "POST", accept=HTML, write=True, form={"x": "1"}),
        Case("comment create missing param json", opened, "teacher", "POST", write=True, form={"x": "1"},
             headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("comment destroy other html", f"{opened}/{cm}", "teacher", "DELETE", accept=HTML, write=True),
        Case("comment destroy logged out html", f"{opened}/{cm}", None, "DELETE", accept=HTML, write=True),
        Case("comment destroy other xhr", f"{opened}/{cm}", "outsider", "DELETE", write=True,
             headers={"X-Requested-With": "XMLHttpRequest"}),
    ]


SETS["comments"] = comments
SETS["all"] = lambda s: [c for k in ("mf", "snippet", "devkeys", "undelete", "k5", "pages", "wiki", "jwts", "comments") for c in SETS[k](s)]


def templates(s):
    base = f"/api/v1/courses/{s['course']}/block_editor_templates"
    draft, published, outside = s["templates"]
    data = {"name": "Test", "description": "Example", "node_tree": {"foo": [1, "two"]},
            "template_type": "block", "thumbnail": "image", "workflow_state": "active"}
    cases = []

    def request(name, path="", who="radmin", method="GET", body=None, headers=None):
        cases.append(Case("templates " + name, base + path, who, method, json_body=body,
                          headers=headers or {}, write=True))

    request("index")
    request("drafts", "?drafts=true&include[]=node_tree&include[]=thumbnail")
    request("noneditor", "?drafts=true", "s1")
    request("filtered", "?drafts=true&type[]=section&type[]=page&sort=name&order=asc")
    request("index outsider", who="outsider")
    request("index logged out", who=None)
    request("create defaults", method="POST", body={})
    request("create", method="POST", body=data)
    request("update", f"/{published}", method="PUT", body={"name": "Other", "description": None, "node_tree": '{"n":1}'})
    request("update empty", f"/{published}", method="PUT", body={})
    request("publish", f"/{draft}/publish", method="POST")
    request("republish", f"/{published}/publish", method="POST")
    request("delete", f"/{published}", method="DELETE")
    request("other course", f"/{outside}", method="PUT", body=data)
    request("missing", "/999999999", method="DELETE")
    request("token", who=None, headers={"Authorization": "Bearer " + s["bearers"]["radmin_plain"]})
    for who in ("radmin", "teacher", "outsider", None):
        request(f"can_edit {who}", "/can_edit", who)
        if who != "radmin":
            request(f"create {who}", who=who, method="POST", body=data)
    return cases


def duration(s):
    base = f"/api/v1/courses/{s['career']}/pages"
    duration_id = s["duration"]
    cases = [Case("career " + suffix, base + suffix, write=True)
             for suffix in ("", "/intro", "/restricted", "/missing")]
    cases += [Case("career " + name, f"/api/v1/courses/{s[name]}/pages/intro", write=True)
              for name in ("private", "off")]

    def request(name, attrs, create=False, who="teacher"):
        page = {"estimated_duration_attributes": attrs}
        if create:
            page["title"] = "New Page"
        cases.append(Case("duration " + name, base if create else base + "/intro", who,
                          "POST" if create else "PUT", json_body={"wiki_page": page}, write=True))

    request("create", {"minutes": 20}, True)
    request("create unknown id", {"id": duration_id, "minutes": 20}, True)
    request("create destroy", {"_destroy": True}, True)
    request("create bad minutes", {"minutes": "bad"}, True)
    request("create decimal", {"minutes": 1.25}, True)
    request("replace", {"minutes": 15})
    request("missing id", {"id": 999999999, "minutes": 1})
    request("bad id", {"id": "bad", "minutes": 1})
    request("update", {"id": duration_id, "minutes": 3})
    request("update decimal", {"id": str(duration_id), "minutes": "1.255"})
    request("update invalid", {"id": duration_id, "minutes": "bad"})
    request("delete", {"id": duration_id, "_destroy": "1"})
    request("destroy no id", {"_destroy": True})
    request("student", {"minutes": 5}, who="s1")
    request("outsider", {"minutes": 5}, who="outsider")
    cases.append(Case("blocks missing", f"/api/v1/courses/{s['bce']}/pages", "teacher", "POST",
                      json_body={"wiki_page": {"title": "Blocks", "block_editor_attributes": {"version": "1"}}}, write=True))
    return cases


def wiki23(s):
    c, g, item = s["course"], s["group"], s["item"]
    public = f"/courses/{s['public']}"
    paths = [
        ("study student", f"/courses/{c}/pages/plain-page", "s1"),
        ("study teacher", f"/courses/{c}/pages/plain-page", "teacher"),
        ("notebook student", f"/courses/{s['bce']}/pages/notes", "s1"),
        ("notebook teacher", f"/courses/{s['bce']}/pages/notes", "teacher"),
        ("course blank slug", f"/courses/{c}/wiki/%21%21/revisions", "teacher"),
        ("group blank slug", f"/groups/{g}/wiki/%21%21/revisions", "s1"),
        ("new teacher", f"/courses/{c}/pages/new", "teacher"),
        ("new student", f"/courses/{c}/pages/new", "s1"),
        ("new outsider", f"/courses/{c}/pages/new", "outsider"),
        ("new logged out", f"/courses/{c}/pages/new", None),
        ("new action", f"/courses/{c}/new_page", "teacher"),
        ("group new slug", f"/groups/{g}/pages/new", "s1"),
        ("group new action", f"/groups/{g}/new_page", "s1"),
        ("group titleize", f"/groups/{g}/pages/my-ABC?titleize=0", "s1"),
        ("group titleize edit", f"/groups/{g}/pages/my-ABC/edit?titleize=0", "s1"),
        ("group numeric redirect", f"/groups/{g}/pages/{s['gpage']}?titleize=0", "s1"),
        ("group module", f"/groups/{g}/pages/new?module_item_id={item}", "s1"),
        ("group bad module", f"/groups/{g}/pages/new?module_item_id=99999999", "s1"),
        ("group restricted", f"/groups/{g}/pages/limited", "s1"),
        ("group restricted edit", f"/groups/{g}/pages/limited/edit", "s1"),
        ("group restricted front", f"/groups/{g}/wiki", "s1"),
        ("missing front", f"/courses/{s['bce']}/wiki", "s1"),
        ("missing front logged out", f"/courses/{s['bce']}/wiki", None),
        ("restricted front", public + "/wiki", "s1"),
        ("restricted anonymous", public + "/pages/restricted", None),
        ("anonymous module", public + f"/pages/public?module_item_id={item}", None),
        ("anonymous missing module", public + "/pages/public?module_item_id=999999999", None),
        ("deleted", f"/courses/{s['del_course']}/pages/plain-page", "teacher"),
        ("deleted front", f"/courses/{s['del_course']}/wiki", "teacher"),
        ("sis page", "/courses/sis_course_id:SIS1/pages/plain-page", "radmin"),
        ("sis redirect", "/courses/sis_course_id:SIS1/wiki/plain-page/revisions", "radmin"),
        ("career html", f"/courses/{s['career']}/pages/intro", "teacher"),
        ("career front", f"/courses/{s['career']}/wiki", "teacher"),
        ("homeroom html", f"/courses/{s['homeroom']}/pages/intro", "k5t"),
        ("homeroom front", f"/courses/{s['homeroom']}/wiki", "k5s"),
    ]
    return [Case(name, url, who, accept=HTML, write=True) for name, url, who in paths] + [
        Case("version type casts", f"/api/v1/courses/{c}/pages/history/revisions/latest", "teacher", write=True),
    ]


def profiles(s):
    path = f"/groups/{s['group']}/users/"
    return [Case(f"group profile {who}", path + str(s["kid"]), who, accept=HTML, write=True)
            for who in ("teacher", "s1", "radmin", "outsider", None)] + [
        Case("group profile self", path + "self", "s1", accept=HTML, write=True),
        Case("group missing user", path + "99999999", "s1", accept=HTML, write=True),
    ]


def context23(s):
    base = f"/courses/{s['course']}/users/{s['kid']}/usage"
    group = f"/groups/{s['group']}/users/{s['kid']}/usage"
    cases = profiles(s) + [
        Case("usage json", base + ".json", "teacher"),
        Case("usage html", base, "teacher", accept=HTML),
        Case("usage page 2", base + "?page=2", "teacher", accept=HTML),
        Case("group usage admin", group, "radmin", accept=HTML),
        Case("group usage student", group, "s1", accept=HTML),
        Case("group usage anonymous", group, accept=HTML),
    ]
    base = f"/courses/{s['course']}/undelete/"
    for kind, key in [("group_category", "gc"), ("group", "other"), ("assignment_group", "ag"),
                      ("assignment_group", "assignments"), ("assignment", "assignment"), ("wiki_page", "deleted_page"),
                      ("discussion_topic", "topic"), ("context_module", "unit"), ("wrong", "unit")]:
        cases.append(Case(f"restore {key} {kind}", f"{base}{kind}_{s[key]}", "teacher", "POST", form={}))
    for who in ("s1", None):
        cases.append(Case(f"restore unauthorized {who}", f"{base}group_category_{s['gc']}", who, "POST", form={}))
    for case in cases:
        case.write = True
    return cases


def chrome23(s):
    xhr = {"X-Requested-With": "XMLHttpRequest"}
    cases = [
        Case("career validation " + str(who), f"/courses/{s['course']}/canvas_career_validation", who,
             accept="application/json", headers=xhr)
        for who in ("radmin", "teacher", "s1", None)
    ]
    cases += [Case("error index " + str(who), "/error_reports", who, accept="application/json")
              for who in ("sadmin", "teacher", None)]
    cases += [
        Case("error show", f"/error_reports/{s['report']}", "sadmin", accept="application/json"),
        Case("error missing", "/error_reports/999999999", "sadmin", accept="application/json"),
    ]
    cases += [Case("router 404 " + label, "/some/image", accept=accept, headers=hdr)
              for label, accept, hdr in [
                  ("xhr", HTML, xhr), ("text", "text/plain", {}),
                  ("unknown bearer", HTML, {"Authorization": "Bearer bad-token"}),
                  ("bearer", HTML, {"Authorization": "Bearer " + s["bearers"]["radmin_plain"]}),
              ]]
    for path in ("/help_links", "/post_message_forwarding", "/post_message_forwarding?token=invalid"):
        for accept in (HTML, "application/json", "*/*"):
            cases.append(Case("xhr " + path + " " + accept, path, "teacher", accept=accept, headers=xhr))
        cases.append(Case("browser " + path, path, accept=HTML))
    for who in (None, "teacher"):
        for body in ([], {"error": "wrong"}, {"error": False}, {"error": {"username": "denied"}}):
            cases.append(Case(f"error create {who} {body}", "/api/v1/error_reports", who, "POST", json_body=body))
    cases += [Case("error web params", "/error_reports", "teacher", "POST", accept=HTML, form={"error": "wrong"}),
              Case("help token", "/help_links?session_token=bad", "teacher", accept=HTML)]
    cases += [Case("JWT " + k, "/api/v1/jwts/refresh", "teacher", "POST", headers=RCS, form={"jwt": token})
              for k, token in s["refresh"].items()]
    for case in cases:
        case.write = True
    return cases


def privacy23(s):
    return [Case(f"help privacy {who} {accept}", "/help_links", who, accept=accept, write=True)
            for who in (None, "teacher") for accept in (HTML, "application/json")]


def k523(s):
    cases = [Case(f"k5 {c} {who}", f"/courses/{s[c]}", who, accept=HTML, write=True)
             for c in ("subj", "homeroom")
             for who in ("k5t", "k5s", "invited", "observer", "visitor", "fake", "radmin", "outsider", None)]
    cases += [Case(f"k5 reload {c}", f"/courses/{s[c]}?for_reload=1", "k5t", accept=HTML, write=True)
              for c in ("subj", "homeroom")]
    return cases + [Case("k5 claim", f"/courses/{s['created']}", "k5t", accept=HTML, write=True)]


def restore23(s):
    base = f"/courses/{s['course']}/undelete/"
    group = f"/groups/{s['group']}/undelete/"
    cases = [Case(f"restore {key}", f"{base}{kind}_{s[key]}", "teacher", "POST", form={}, write=True)
             for kind, key in (("context_module", "tagged_unit"), ("discussion_topic", "graded_topic"),
                               ("assignment", "linked_assignment"), ("quiz", "quiz"), ("quiz", "graded_quiz"),
                               ("collaboration", "collaboration"), ("rubric", "rubric"), ("attachment", "file"),
                               ("enrollment", "enrollment"))]
    return cases + [Case("group restore " + key, f"{group}{kind}_{s[key]}", "s1", "POST", form={}, write=True)
                    for kind, key in (("wiki_page", "deleted_group_page"), ("wiki_page", "deleted_course_page"),
                                      ("assignment", "linked_assignment"))]


def syllabus23(s):
    return [Case(f"syllabus {who}", f"/courses/{s['homeroom']}", who, accept=HTML, write=True)
            for who in ("k5s", "k5t")]


SETS.update(templates=templates, duration=duration, wiki23=wiki23, context23=context23, profiles=profiles,
            chrome23=chrome23, privacy23=privacy23, k523=k523, syllabus23=syllabus23, restore23=restore23,
            messages23=profiles)
