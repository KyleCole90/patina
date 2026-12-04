"""student-view gate 1 cases. Each request goes as "sv" (the teacher in
Student View), an authorized user, a refused user, and nobody."""
from dataclasses import dataclass, field

@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None

HTML = "text/html"
XHR = {"X-Requested-With": "XMLHttpRequest"}
WHO = ["sv", "teacher", "s1", None]

def pages(s):
    c, g, a = s["course"], s["group"], s["account"]
    paths = [
        f"/courses/{c}", f"/courses/{c}/settings", f"/courses/{c}/statistics", f"/courses/{c}/confirm_action",
        f"/courses/{c}/users/prior", f"/courses/{c}/user_services", f"/courses/{c}/link_validator",
        f"/courses/{c}/modules/progressions", f"/courses/{c}/modules", f"/courses/{c}/assignments/{s['asg']}",
        f"/groups/{g}/user_services", f"/courses/{c}/collaborations", f"/groups/{g}/collaborations",
        f"/courses/{c}/collaborations/{s['collab']}", f"/courses/{c}/conferences", f"/groups/{g}/conferences",
        f"/courses/{c}/conferences/{s['conf']}", f"/courses/{c}/conferences/{s['conf']}/join",
        f"/courses/{c}/conferences/{s['conf']}/settings", f"/groups/{g}/conferences/{s['gconf']}",
        f"/accounts/{a}", f"/accounts/{a}/settings", f"/accounts/{a}/users", f"/accounts/{a}/statistics",
        "/profile", "/profile/settings", "/profile/communication", "/conversations", "/inbox", "/dashboard",
        "/", f"/users/{s['s1']}", f"/users/{s['fake']}", f"/users/{s['s1']}/page_views",
        f"/eportfolios/{s['port']}", "/dashboard/eportfolios", f"/users/{s['s1']}/pseudonyms/{s['s1_p']}/edit",
        f"/about/{s['s1']}",
    ]
    return [Case(f"{p} {w}", p, w, accept=HTML) for p in paths for w in WHO]

def api(s):
    c, g, a = s["course"], s["group"], s["account"]
    paths = [
        f"/api/v1/courses/{c}/conferences", f"/api/v1/groups/{g}/conferences", f"/api/v1/courses/{c}/collaborations",
        f"/api/v1/accounts/{a}", f"/api/v1/accounts/{a}/courses", "/api/v1/conversations/unread_count",
        f"/api/v1/users/self/eportfolios", f"/api/v1/eportfolios/{s['port']}",
        f"/api/v1/users/{s['s1']}/communication_channels", "/api/v1/eportfolios/999999",
        f"/api/v1/eportfolios/{s['port']}/pages", f"/eportfolios/{s['port']}.json",
        f"/courses/{c}/conferences/999999/settings", f"/groups/{g}/collaborations/999999",
    ]
    out = [Case(f"api {p} {w}", p, w) for p in paths for w in WHO]
    for w in WHO:
        out.append(Case(f"student_view json {w}", f"/courses/{c}/student_view", w, "POST"))
    return out

def writes(s):
    c, g = s["course"], s["group"]
    out = []
    for w in WHO:
        out += [
            Case(f"collab create {w}", f"/courses/{c}/collaborations", w, "POST", headers=XHR,
                 form={"collaboration[title]": "New", "collaboration[collaboration_type]": "EtherPad"}, write=True),
            Case(f"collab update {w}", f"/courses/{c}/collaborations/{s['collab']}", w, "PUT", headers=XHR,
                 form={"collaboration[title]": "Renamed"}, write=True),
            Case(f"collab delete {w}", f"/courses/{c}/collaborations/{s['collab']}", w, "DELETE", headers=XHR, write=True),
            Case(f"conf create {w}", f"/courses/{c}/conferences", w, "POST", headers=XHR,
                 form={"web_conference[title]": "C2", "web_conference[conference_type]": "BigBlueButton"}, write=True),
            Case(f"conf update {w}", f"/courses/{c}/conferences/{s['conf']}", w, "PUT", headers=XHR,
                 form={"web_conference[title]": "C3"}, write=True),
            Case(f"conf close {w}", f"/courses/{c}/conferences/{s['conf']}/close", w, "POST", headers=XHR, write=True),
            Case(f"update_profile {w}", "/profile/update_profile", w, "PUT", headers=XHR,
                 form={"user[short_name]": "Shorty"}, write=True),
            Case(f"cc create {w}", f"/users/{s['s1']}/communication_channels", w, "POST", headers=XHR,
                 form={"communication_channel[address]": "x@example.com", "communication_channel[type]": "email"}, write=True),
            Case(f"pseudonym create {w}", f"/users/{s['s1']}/pseudonyms", w, "POST", headers=XHR,
                 form={"pseudonym[unique_id]": "new1@example.com"}, write=True),
            Case(f"pseudonym update {w}", f"/users/{s['s1']}/pseudonyms/{s['s1_p']}", w, "PUT", headers=XHR,
                 form={"pseudonym[unique_id]": "s1b@example.com"}, write=True),
        ]
    return out

SETS = {"pages": pages, "api": api, "writes": writes}
