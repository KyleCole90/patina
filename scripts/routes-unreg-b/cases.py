"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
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

J = {"Accept": "application/json"}
PEOPLE = ["teacher", "s1", "s2", "outsider", "admin", None]

def b1(s):
    out = []
    for p in ["/api/lti/security/jwks", "/internal/services/jwks", "/login/oauth2/jwks"]:
        out += [Case(f"jwks {p}", p), Case(f"jwks {p} json", p, "s1", headers=J),
                Case(f"jwks {p} rotation_check", p + "?rotation_check=1")]
    oc = "/api/lti/security/openid-configuration"
    out += [Case("openid missing", oc), Case("openid bad", oc + "?registration_token=abc"),
            Case("openid empty", oc + "?registration_token="), Case("openid logged in bad", oc + "?registration_token=a.b.c", "teacher")]
    c = s["course"]
    for who in PEOPLE:
        out += [Case(f"wz index {who}", f"/api/v1/courses/{c}/web_zip_exports", who, headers=J),
                Case(f"wz index per_page {who}", f"/api/v1/courses/{c}/web_zip_exports?per_page=1&page=2", who, headers=J),
                Case(f"wz show own {who}", f"/api/v1/courses/{c}/web_zip_exports/{s['wz1']}", who, headers=J),
                Case(f"wz show other {who}", f"/api/v1/courses/{c}/web_zip_exports/{s['wz2']}", who, headers=J),
                Case(f"wz show missing {who}", f"/api/v1/courses/{c}/web_zip_exports/999999", who, headers=J),
                Case(f"progress cancel s1 {who}", f"/api/v1/progress/{s['prog_s1']}/cancel", who, "POST", J,
                     form={"message": "stop"}, write=True, rows=f"select id, workflow_state, message, updated_at from progresses order by id"),
                Case(f"progress cancel none {who}", f"/api/v1/progress/{s['prog_none']}/cancel", who, "POST", J, form={}, write=True,
                     rows="select id, workflow_state, message, updated_at from progresses order by id")]
    out += [Case("wz bad course", "/api/v1/courses/999999/web_zip_exports", "s1", headers=J),
            Case("wz course2 disabled", f"/api/v1/courses/{s['course2']}/web_zip_exports", "s1", headers=J),
            Case("progress cancel t no msg", f"/api/v1/progress/{s['prog_t']}/cancel", "teacher", "POST", J, form={}, write=True,
                 rows="select id, workflow_state, message, updated_at from progresses order by id"),
            Case("progress cancel done", f"/api/v1/progress/{s['prog_done']}/cancel", "s1", "POST", J, form={"message": "x"}, write=True,
                 rows="select id, workflow_state, message, updated_at from progresses order by id"),
            Case("progress cancel missing", "/api/v1/progress/999999/cancel", "s1", "POST", J, form={}, write=True,
                 rows="select id, workflow_state, message from progresses order by id")]
    return out

def b2(s):
    out = []
    a = s["account"]
    base = f"/api/v1/accounts/{a}/temporary_enrollment_pairings"
    pr = "select id, workflow_state, deleted_by_id, updated_at from temporary_enrollment_pairings order by id"
    for who in PEOPLE:
        out += [Case(f"tep index {who}", base, who, headers=J),
                Case(f"tep index self {who}", "/api/v1/accounts/self/temporary_enrollment_pairings", who, headers=J),
                Case(f"tep new {who}", base + "/new", who, headers=J),
                Case(f"tep destroy {who}", f"{base}/{s['pairing']}", who, "DELETE", J, write=True, rows=pr)]
        for c in ["course", "course2", "course3"]:
            out += [Case(f"ss log {c} {who}", f"/api/v1/courses/{s[c]}/smartsearch/log?q=x&a=1", who, headers=J),
                    Case(f"ss index_status {c} {who}", f"/api/v1/courses/{s[c]}/smartsearch/index_status", who, headers=J)]
    out += [Case("tep destroy missing", f"{base}/999999", "admin", "DELETE", J, write=True, rows=pr),
            Case("tep destroy bad account", f"/api/v1/accounts/999999/temporary_enrollment_pairings/{s['pairing2']}", "admin", "DELETE", J, write=True, rows=pr),
            Case("ss log missing course", "/api/v1/courses/999999/smartsearch/log", "s1", headers=J)]
    return out

def b3(s):
    out = []
    c, a = s["course"], s["account"]
    tr = "select id, name, updated_at from enrollment_terms order by id"
    for who in PEOPLE + ["sa"]:
        out += [Case(f"notebook {who}", f"/courses/{c}/notebook", who),
                Case(f"notebook json {who}", f"/courses/{c}/notebook", who, headers=J),
                Case(f"messages show {who}", f"/users/{s['s1_user']}/messages/{s['msg']}", who),
                Case(f"messages show wrong user {who}", f"/users/{s['s1_user']}/messages/{s['msg2']}", who),
                Case(f"find_recipients {who}", "/conversations/find_recipients?search=stu", who, headers=J),
                Case(f"find_recipients ctx {who}", f"/conversations/find_recipients?context=course_{c}", who, headers=J),
                Case(f"sis_imports web {who}", f"/accounts/{a}/sis_imports", who, headers=J),
                Case(f"sis_imports web show {who}", f"/accounts/{a}/sis_imports/{s['batch']}", who, headers=J),
                Case(f"sis_imports web html {who}", f"/accounts/{a}/sis_imports", who),
                Case(f"terms patch {who}", f"/accounts/{a}/terms/{s['term']}", who, "PATCH", J,
                     form={"enrollment_term[name]": f"Spring {who}"}, write=True, rows=tr)]
    rp = "/oauth/redirect_proxy"
    out += [Case("proxy q", f"{rp}?state={s['state_q']}&code=abc+d"), Case("proxy nq", f"{rp}?state={s['state_nq']}&code=x&other=1"),
            Case("proxy nocode", f"{rp}?state={s['state_nq']}"), Case("proxy exp", f"{rp}?state={s['state_exp']}&code=1"),
            Case("proxy missing", rp), Case("proxy bad", f"{rp}?state=abc"), Case("proxy logged in", f"{rp}?state={s['state_q']}&code=z", "s1"),
            Case("messages show missing", f"/users/{s['s1_user']}/messages/999999", "sa"),
            Case("messages show index", f"/users/{s['s1_user']}/messages", "sa"),
            Case("sis_imports web show missing", f"/accounts/{a}/sis_imports/999999", "admin", headers=J),
            Case("notebook missing course", "/courses/999999/notebook", "s1")]
    return out

def b4(s):
    out = []
    a = s["account"]
    tr = "select id, workflow_state, updated_at from access_tokens order by id"
    for who in PEOPLE:
        for sub in ["account", "sub1", "subsub", "sub_del", "other_root"]:
            out.append(Case(f"sub_accounts show {sub} {who}", f"/accounts/{a}/sub_accounts/{s[sub]}", who, headers=J))
        out.append(Case(f"sub_accounts show html {who}", f"/accounts/{a}/sub_accounts/{s['sub1']}", who))
        for t in ["tok_pending", "tok_active", "tok_other"]:
            out.append(Case(f"token activate {t} {who}", f"/profile/tokens/{s[t]}/activate", who, "POST", J, form={}, write=True, rows=tr))
    out += [Case("sub_accounts show nested ctx", f"/accounts/{s['sub1']}/sub_accounts/{s['subsub']}", "admin", headers=J),
            Case("sub_accounts show up", f"/accounts/{s['sub1']}/sub_accounts/{a}", "admin", headers=J),
            Case("sub_accounts show junk", f"/accounts/{a}/sub_accounts/{s['sub1']}abc", "admin", headers=J),
            Case("token activate missing", "/profile/tokens/999999/activate", "s1", "POST", J, form={}, write=True, rows=tr),
            Case("token activate html", f"/profile/tokens/{s['tok_pending']}/activate", "s1", "POST", form={}, write=True, rows=tr)]
    return out

SETS = {"b1": b1, "b2": b2, "b3": b3, "b4": b4}
