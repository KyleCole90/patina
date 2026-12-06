"""Gate 1 flows for hits-auth. Each flow is (name, fn(side)); fn sends the
steps through side.req and may read side.state() from the last redirect."""
import base64, hashlib, hmac, json

KEY = b"68ddd5576efad4bc90eed3ab0543a1112b0f51ec9425573a80a96cbc4a9e12b6"
NOW_TS = 1796472000  # 2026-12-05T12:00:00Z (flows.py's TEST_NOW)


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(claims):
    h = b64(b'{"typ":"JWT","alg":"HS256"}')
    p = b64(json.dumps(claims).encode())
    sig = hmac.new(KEY, f"{h}.{p}".encode(), hashlib.sha256).digest()
    return f"{h}.{p}.{b64(sig)}"


def oidc(s):
    F = []

    def flow(name):
        def deco(fn):
            F.append((name, fn))
            return fn
        return deco

    for who in (None, "u"):
        w = who or "anon"
        F.append((f"new plain {w}", lambda d, who=who: d.req("GET", "/login/openid_connect", who=who)))
        F.append((f"new login_hint force_login {w}", lambda d, who=who: d.req("GET", "/login/openid_connect?login_hint=cody&force_login=1", who=who)))
        F.append((f"new by id ap2 {w}", lambda d, who=who: d.req("GET", f"/login/openid_connect/{s['ap2']}", who=who)))
    for q in ["target_link_uri=/courses", "target_link_uri=http://google.com", "target_link_uri=/login/canvas",
              "target_link_uri=http://www.example.com/courses?x=1", "target_link_uri=https://www.example.com/a",
              "target_link_uri=ftp://www.example.com/a", "target_link_uri=", "iss=https://secondprovider", "iss=nope",
              "iss=", "force_login=0", "force_login=TRUE", "login_hint=a%20b%2Bc%26d", "login_hint[x]=1", "id=" + str(s["ap3"]),
              "id=" + str(s["canvas_ap"]), "id=abc"]:
        F.append((f"new ?{q}", lambda d, q=q: d.req("GET", f"/login/openid_connect?{q}")))
    for path in [f"/login/openid_connect/{s['ap3']}", f"/login/openid_connect/{s['ap4']}", f"/login/openid_connect/{s['canvas_ap']}",
                 "/login/openid_connect/999999", f"/login/openid_connect/{s['ap1']}?iss=third"]:
        F.append((f"new {path}", lambda d, path=path: d.req("GET", path)))
    F.append(("new POST", lambda d: d.req("POST", "/login/openid_connect", form={"login_hint": "cody"})))
    F.append(("new POST target", lambda d: d.req("POST", "/login/openid_connect", form={"target_link_uri": "/courses"})))

    def login(ap_path, who=None, extra=""):
        def run(d):
            d.req("GET", ap_path, who=who)
            st = d.state()
            d.req("GET", f"/login/oauth2/callback?code=code&state={st}{extra}", who=who)
            d.req("GET", "/login", who=who)
        return run

    F.append(("callback no token_url", login("/login/openid_connect")))
    F.append(("callback refused", login(f"/login/openid_connect/{s['ap2']}")))
    F.append(("callback no such host", login(f"/login/openid_connect/{s['ap3']}")))
    F.append(("callback POST", lambda d: (d.req("GET", "/login/openid_connect"),
                                          d.req("POST", "/login/oauth2/callback", form={"code": "c", "state": d.state()}))))
    F.append(("callback twice", lambda d: (d.req("GET", "/login/openid_connect"), d.req("GET", "/login/openid_connect"),
                                           d.req("GET", f"/login/oauth2/callback?code=code&state={d.state()}"),
                                           d.req("GET", f"/login/oauth2/callback?code=code&state={d.state()}"))))
    F.append(("callback with return_to", lambda d: (d.req("GET", "/login/openid_connect?target_link_uri=/courses"),
                                                    d.req("GET", f"/login/oauth2/callback?code=code&state={d.state()}"))))
    F.append(("callback logged in", login("/login/openid_connect", who="u")))
    F.append(("callback error_description", lambda d: d.req("GET", "/login/oauth2/callback?error_description=Access+denied")))
    F.append(("callback error_description markup", lambda d: d.req("GET", "/login/oauth2/callback?error_description=%3Cb%3Ex%3C/b%3E")))
    F.append(("callback missing state", lambda d: d.req("GET", "/login/oauth2/callback?code=x")))
    F.append(("callback blank state", lambda d: d.req("GET", "/login/oauth2/callback?code=x&state=+")))
    F.append(("callback missing code", lambda d: d.req("GET", "/login/oauth2/callback?state=x")))
    F.append(("callback bad state", lambda d: d.req("GET", "/login/oauth2/callback?code=x&state=garbage")))
    F.append(("callback expired state", lambda d: d.req("GET", "/login/oauth2/callback?code=x&state=" +
                                                         jwt({"aac_id": s["ap1"], "nonce": "n", "exp": NOW_TS - 10}))))
    F.append(("callback no nonce", lambda d: d.req("GET", "/login/oauth2/callback?code=x&state=" +
                                                    jwt({"aac_id": s["ap1"], "exp": NOW_TS + 100}))))
    F.append(("callback nonce mismatch", lambda d: (d.req("GET", "/login/openid_connect"),
                                                     d.req("GET", "/login/oauth2/callback?code=x&state=" +
                                                           jwt({"aac_id": s["ap1"], "nonce": "other", "exp": NOW_TS + 100})))))
    F.append(("callback no session nonce", lambda d: d.req("GET", "/login/oauth2/callback?code=x&state=" +
                                                            jwt({"aac_id": s["ap1"], "nonce": "n", "exp": NOW_TS + 100}))))
    return F



def pace(s):
    F = []
    c = s["course"]
    api = "application/json"

    def r(method, path, tok="t_tok", **kw):
        return lambda d: d.req(method, path, token=tok, accept=api, **kw)

    def add(name, method, path, **kw):
        F.append((name, r(method, path, **kw)))
        if "tok" not in kw:
            F.append((name + " student", r(method, path, tok="s1_tok", **{k: v for k, v in kw.items()})))
            F.append((name + " anon", lambda d, m=method, p=path, kw=kw: d.req(m, p, accept=api, **kw)))

    sec = lambda x, tail="pace": f"/api/v1/courses/{c}/sections/{x}/{tail}"
    enr = lambda x, tail="pace": f"/api/v1/courses/{c}/student_enrollments/{x}/{tail}"
    # show
    add("show section A (own pace)", "GET", sec(s["sec_a"]))
    add("show section B (primary duplicated)", "GET", sec(s["sec_b"]))
    F.append(("show unrelated section", r("GET", sec(s["other_sec"]))))
    F.append(("show missing section", r("GET", sec(999999))))
    F.append(("show section abc", r("GET", sec("abc"))))
    F.append(("show sis section", r("GET", sec("sis_section_id:nope"))))
    F.append(("show missing course", r("GET", f"/api/v1/courses/999999/sections/{s['sec_a']}/pace")))
    F.append(("show bare course section (no paces)", r("GET", f"/api/v1/courses/{s['bare']}/sections/{s['bare_sec']}/pace")))
    add("show enrollment e1 (section A template)", "GET", enr(s["e1"]))
    F.append(("show enrollment e2 (own pace, lost job)", r("GET", enr(s["e2"]))))
    F.append(("show enrollment e3 (primary template)", r("GET", enr(s["e3"]))))
    F.append(("show teacher enrollment", r("GET", enr(s["teacher_e"]))))
    F.append(("show other course enrollment", r("GET", enr(s["bare_e"]))))
    # create
    add("create section B (from primary)", "POST", sec(s["sec_b"], "paces"))
    F.append(("create section A (existing)", r("POST", sec(s["sec_a"], "paces"))))
    F.append(("create section B unpublished (flag off)", r("POST", sec(s["sec_b"], "paces"), form={"workflow_state": "unpublished"})))
    F.append(("create bare section (new empty pace)", r("POST", f"/api/v1/courses/{s['bare']}/sections/{s['bare_sec']}/paces")))
    F.append(("create unrelated section", r("POST", sec(s["other_sec"], "paces"))))
    F.append(("create enrollment e1", r("POST", enr(s["e1"], "paces"))))
    F.append(("create enrollment e2 (existing)", r("POST", enr(s["e2"], "paces"))))
    # update
    body = {"pace": {"end_date": "2027-01-15", "exclude_weekends": False, "hard_end_dates": True,
                     "course_pace_module_items_attributes": [{"id": s["a_items"][0], "duration": 9}, {"module_item_id": s["tag2"], "duration": 1}]}}
    add("update section A json", "PATCH", sec(s["sec_a"]), json_body=body)
    F.append(("update section A form", r("PATCH", sec(s["sec_a"]), form={"pace[end_date]": "2027-02-01", "pace[workflow_state]": "active",
                                                                         "pace[selected_days_to_skip][]": ["fri", "sat"]})))
    F.append(("update section A unassignable item", r("PATCH", sec(s["sec_a"]), json_body={"pace": {"course_pace_module_items_attributes": [{"module_item_id": 999999, "duration": 1}]}})))
    F.append(("update section A unchanged item", r("PATCH", sec(s["sec_a"]), json_body={"pace": {"course_pace_module_items_attributes": [{"id": s["a_items"][0], "duration": 4}, {"id": s["a_items"][1], "duration": 6}]}})))
    F.append(("update section A no pace param", r("PATCH", sec(s["sec_a"]), form={"workflow_state": "unpublished"})))
    F.append(("update section A empty pace json", r("PATCH", sec(s["sec_a"]), json_body={"pace": {}})))
    F.append(("update section B (no pace)", r("PATCH", sec(s["sec_b"]), json_body={"pace": {"end_date": "2027-01-01"}})))
    F.append(("update enrollment e2", r("PATCH", enr(s["e2"]), json_body={"pace": {"hard_end_dates": True}})))
    # delete
    add("delete section A", "DELETE", sec(s["sec_a"]))
    F.append(("delete section B (no pace)", r("DELETE", sec(s["sec_b"]))))
    F.append(("delete enrollment e2", r("DELETE", enr(s["e2"]))))
    F.append(("delete enrollment e1 (no pace)", r("DELETE", enr(s["e1"]))))
    return F


def ta(s):
    F = []
    c = s["course"]
    for teacher in ("t", "ta", "ct"):
        for who in (teacher + "", "admin"):
            F.append((f"course {teacher} as {who}", lambda d, t=teacher, w=who: d.req("GET", f"/users/{s[t]}/teacher_activity/course/{c}", who=w)))
            for st in ("s1", "s2", "s3"):
                F.append((f"student {st} {teacher} as {who}", lambda d, t=teacher, w=who, st=st: d.req("GET", f"/users/{s[t]}/teacher_activity/student/{s[st]}", who=w)))
    F.append(("course anon", lambda d: d.req("GET", f"/users/{s['t']}/teacher_activity/course/{c}")))
    return F


def disc(s):
    F = []
    for q in ["", "?authentication_provider=canvas", "?canvas_login=1", "?expected_user_id=5", "?confirm=abc&enrollment=e",
              "?authentication_provider=", f"?id={s['ap2']}", "?login_hint=x"]:
        F.append((f"login{q}", lambda d, q=q: d.req("GET", f"/login{q}")))
        F.append((f"login{q} as u", lambda d, q=q: d.req("GET", f"/login{q}", who="u")))
    F.append(("login force_login as u", lambda d: d.req("GET", "/login?force_login=1", who="u")))
    return F


SETS = {"oidc": oidc, "pace": pace, "ta": ta, "disc": disc}
