"""Fault gate case sets for timeparse/diff.py (CASES_DIR=this dir).
`who` names a seed pseudonym (`<who>_p`); None is logged out."""
import urllib.parse
from dataclasses import dataclass, field

@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    headers: dict = field(default_factory=dict)
    form: dict = None
    write: bool = False
    rows: object = None
    raw_body: object = None

JSON_H = {"Accept": "application/json"}
XHR_H = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
PEOPLE = ["admin", "teacher", "student", "outsider", None]

def redis(s):
    """Redis down (fault `redis`): every site that reads or writes Redis."""
    out = []
    cas = s["cas"]
    out.append(Case("cas ticket", "/login/cas?ticket=ST-1", None))
    out.append(Case("cas no ticket", "/login/cas", None))
    tok = {"grant_type": "authorization_code", "code": "abc", "client_id": str(s["dk"]), "client_secret": s["dk_secret"]}
    out.append(Case("oauth2 token code", "/login/oauth2/token", None, "POST", {}, tok, True))
    out.append(Case("oauth2 token code json", "/login/oauth2/token", None, "POST", JSON_H, tok, True))
    out.append(Case("oauth2 token bad secret", "/login/oauth2/token", None, "POST", JSON_H, {**tok, "client_secret": "x"}, True))
    q = urllib.parse.urlencode({"client_id": s["trusted"], "redirect_uri": "http://example.com/cb", "response_type": "code"})
    for who in ["teacher", None]:
        out.append(Case(f"oauth2 auth trusted {who}", f"/login/oauth2/auth?{q}", who, write=True))
    base = f"/accounts/{s['root']}/authentication_providers/{cas}/debugging"
    for who in PEOPLE:
        out.append(Case(f"debug get {who}", base, who, "GET", XHR_H))
        out.append(Case(f"debug start {who}", base, who, "PUT", XHR_H, {}, True))
        out.append(Case(f"debug stop {who}", base, who, "DELETE", XHR_H, {}, True))
        out.append(Case(f"debug get html {who}", base, who, "GET"))
    summ = f"/api/v1/courses/{s['course']}/discussion_topics/{s['topic']}/summaries"
    for who in ["teacher", "student", None]:
        out.append(Case(f"llm summary {who}", summ, who, "POST", JSON_H, {}, True))
    tool = s["tool"]
    sl = f"/api/v1/courses/{s['course']}/external_tools/sessionless_launch?id={tool}"
    for who in ["teacher", "student", "outsider", None]:
        out.append(Case(f"sessionless generate {who}", sl, who, "GET", JSON_H, write=True))
    for who in ["teacher", None]:
        out.append(Case(f"sessionless page {who}", f"/courses/{s['course']}/external_tools/sessionless_launch?verifier=abc", who))
    return out

def jwt(s):
    """jwt_encryption_keys missing (fault `jwt`): the API and pages that sign one."""
    c, a, t, m = s["course"], s["assignment"], s["topic"], s["module"]
    paths = [
        f"/api/v1/courses/{c}/assignments", f"/api/v1/courses/{c}/assignments/{a}",
        f"/api/v1/courses/{c}/assignments/{a}/submissions", f"/api/v1/courses/{c}/discussion_topics",
        f"/api/v1/courses/{c}/discussion_topics/{t}", f"/api/v1/courses/{c}/modules?include[]=items",
        f"/api/v1/courses/{c}/modules/{m}/items", f"/api/v1/calendar_events?type=assignment&context_codes[]=course_{c}&all_events=1",
        f"/api/v1/courses/{c}/assignment_groups?include[]=assignments", f"/api/v1/users/self/upcoming_events",
    ]
    out = [Case(f"{p} {who}", p, who, "GET", JSON_H) for p in paths for who in ["teacher", "student", None]]
    pages = [f"/courses/{c}", f"/courses/{c}/assignments/{a}", f"/courses/{c}/discussion_topics/{t}", f"/courses/{c}/modules"]
    out += [Case(f"{p} {who}", p, who) for p in pages for who in ["teacher", None]]
    return out

SETS = {"redis": redis, "jwt": jwt}
