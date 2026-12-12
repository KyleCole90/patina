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
