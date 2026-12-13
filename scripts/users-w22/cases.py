"""Gate 1 flows for users and profile."""

import json
from urllib.parse import quote
J = "application/json"
XHR = {"X-Requested-With": "XMLHttpRequest"}
HTTPS = {"X-Forwarded-Proto": "https"}
LOGIN = {"pseudonym_session[unique_id]": "sam@example.com", "pseudonym_session[password]": "password123",
         "pseudonym_session[remember_me]": "1"}


def remembered(d):
    """A session that logged in from the remember-me cookie alone."""
    d.req("POST", "/login/canvas", form=LOGIN, headers=HTTPS)
    d.jar = {"pseudonym_credentials": d.jar["pseudonym_credentials"]}
    d.req("GET", "/", headers=HTTPS)


def a(s):
    F = []
    # `require_password_session` after a remember-me login
    F.append(("communication remembered", lambda d: (remembered(d), d.req("GET", "/profile/communication?x=1", headers=HTTPS))))
    F.append(("profile put remembered referer", lambda d: (remembered(d), d.req(
        "PUT", "/profile", form={"user[short_name]": "Z"},
        headers={**HTTPS, "Referer": "https://www.example.com/profile/settings?a=1#frag"}))))
    F.append(("profile put remembered no referer", lambda d: (remembered(d), d.req("PUT", "/profile", form={"user[short_name]": "Z"}, headers=HTTPS))))
    F.append(("profile put remembered odd referer", lambda d: (remembered(d), d.req(
        "PUT", "/profile", form={"user[short_name]": "Z"}, headers={**HTTPS, "Referer": "https://evil.example.org/files/12/download?x"}))))
    F.append(("masquerade get remembered", lambda d: (remembered(d), d.req("GET", f"/users/{s['s2']}/masquerade?q=1", headers=HTTPS))))
    F.append(("masquerade post remembered", lambda d: (remembered(d), d.req(
        "POST", f"/users/{s['s2']}/masquerade", headers={**HTTPS, "Referer": "https://www.example.com/users/2"}))))
    # `require_registered_user`'s HTML page
    F.append(("observees unregistered", lambda d: d.req("GET", "/profile/observees", who="pre")))
    F.append(("profile put unregistered", lambda d: d.req("PUT", "/profile", who="pre", form={"user[short_name]": "P"})))
    F.append(("qr login unregistered", lambda d: d.req("GET", "/profile/qr_mobile_login", who="pre")))
    F.append(("user_services delete unregistered", lambda d: d.req("DELETE", "/profile/user_services/1", who="pre")))
    F.append(("user_services json unregistered", lambda d: d.req("DELETE", "/profile/user_services/1", who="pre", accept=J, headers=XHR)))
    # `NotificationPolicy.setup_for` raising RecordInvalid outside an XHR
    F.append(("communication_update bad frequency", lambda d: d.req(
        "PUT", "/profile/communication_update", who="s1",
        form={"channel_id": str(s["s1_cc"]), "category": "due_date", "frequency": "hourly"})))
    F.append(("communication_update bad frequency xhr", lambda d: d.req(
        "PUT", "/profile/communication_update", who="s1", accept=J, headers=XHR,
        form={"channel_id": str(s["s1_cc"]), "category": "due_date", "frequency": "hourly"})))
    # a Spanish user: past announcements, odd preference values
    F.append(("past announcements es", lambda d: d.req("GET", "/account_notifications", who="s2")))
    F.append(("past announcements en", lambda d: d.req("GET", "/account_notifications", who="s1")))
    F.append(("communication es odd prefs", lambda d: d.req("GET", "/profile/communication", who="s2")))
    # ids the way each action reads them
    F.append(("custom colors sis id", lambda d: d.req("GET", "/api/v1/users/sis_user_id:sis-1/colors", who="admin", accept=J)))
    F.append(("custom colors missing sis id", lambda d: d.req("GET", "/api/v1/users/sis_user_id:nope/colors", who="admin", accept=J)))
    F.append(("settings uuid id", lambda d: d.req("GET", "/api/v1/users/abc/settings", who="admin", accept=J)))
    F.append(("observees sis id", lambda d: d.req("GET", "/api/v1/users/sis_user_id:sis-1/observers", who="admin", accept=J)))
    F.append(("observers numeric id", lambda d: d.req("GET", f"/api/v1/users/{s['sis_u']}/observers", who="admin", accept=J)))
    F.append(("observers with include", lambda d: d.req("GET", f"/api/v1/users/{s['sis_u']}/observers?include[]=avatar_url", who="admin", accept=J)))
    F.append(("observees index admin", lambda d: d.req("GET", f"/api/v1/users/{s['obs']}/observees", who="admin", accept=J)))
    F.append(("observees index self", lambda d: d.req("GET", f"/api/v1/users/{s['obs']}/observees", who="obs", accept=J)))
    F.append(("user show sis id", lambda d: d.req("GET", "/users/sis_user_id:sis-1", who="admin")))
    F.append(("admin_merge sis id", lambda d: d.req("GET", "/users/sis_user_id:sis-1/admin_merge", who="admin")))
    F.append(("teacher_activity sis id", lambda d: d.req("GET", f"/users/sis_user_id:sis-1/teacher_activity/course/{s['c']}", who="admin")))
    F.append(("manageable_courses odd course", lambda d: d.req(
        "GET", f"/users/{s['admin']}/manageable_courses?current_course_id=abc", who="admin", accept=J)))
    F.append(("api show 12abc", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}abc", who="admin", accept=J)))
    F.append(("comm messages sis", lambda d: d.req("GET", "/api/v1/comm_messages?user_id=sis_user_id:sis-1", who="admin", accept=J)))
    # `last_name_first` with a multi-word prior surname
    F.append(("profile put prior surname", lambda d: d.req("PUT", "/profile", who="vd", accept=J, headers=XHR, form={"user[name]": "Ana Van Dyke"})))
    F.append(("api update prior surname", lambda d: d.req("PUT", f"/api/v1/users/{s['vd']}", who="admin", accept=J, form={"user[name]": "Bo Van Dyke"})))
    F.append(("api update other surname", lambda d: d.req("PUT", f"/api/v1/users/{s['vd']}", who="admin", accept=J, form={"user[name]": "Bo Smith"})))
    # `override_sis_stickiness`
    for o in ("false", "0", "true", "abc"):
        F.append((f"api update override_sis_stickiness={o}", lambda d, o=o: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J,
                  form={"override_sis_stickiness": o, "user[name]": "Renamed", "user[short_name]": "Ren", "user[time_zone]": "Lima"})))
    # `EmailAddressValidator` (Mail::Address) shapes
    for e in ("new@localhost", "a..b@ex.com", "bad@ex.", "x@y@z", "\"q r\"@ex.com"):
        F.append((f"api update email {e}", lambda d, e=e: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, form={"user[email]": e})))
    F.append(("invite_users odd emails", lambda d: d.req("POST", f"/courses/{s['c']}/invite_users", who="admin", accept=J,
                                                        json_body={"users": [{"email": "inv@localhost", "name": "Ina Van Dyke"}, {"email": "x+y/z@ex.com"}]})))
    F.append(("create user odd email", lambda d: d.req("POST", f"/api/v1/accounts/{s['root']}/users", who="admin", accept=J,
                                                     form={"user[name]": "Nu", "pseudonym[unique_id]": "nu@localhost", "communication_channel[address]": "nu..x@ex.com"})))
    return F


def ul(s):
    F = []
    c = f"/courses/{s['c']}/user_lists.json"
    acct = f"/accounts/{s['root']}/user_lists.json"
    mixed = ('"Ann A" <ann@example.com>, sisy@example.com, SIS-1, shared@example.com, pending@example.com, '
             '801-555-1234, nobody@example.com, nobody, (555) 555-0000, bad\tname')
    for who in ("t", "admin"):
        F.append((f"v1 course {who}", lambda d, who=who: d.req("POST", c, who=who, accept=J, form={"user_list": mixed})))
    F.append(("v1 account admin", lambda d: d.req("POST", acct, who="admin", accept=J, form={"user_list": mixed})))
    F.append(("v1 account sub admin", lambda d: d.req("POST", f"/accounts/{s['sub']}/user_lists.json", who="sub_admin", accept=J,
                                                       form={"user_list": "sisy@example.com, sisy2"})))
    F.append(("v1 dup logins", lambda d: d.req("POST", c, who="admin", accept=J, form={"user_list": "sisy@example.com, sisy2, SISY2"})))
    F.append(("v1 trusted site admin", lambda d: d.req("POST", c, who="sau", accept=J,
                                                      form={"user_list": "saonly@example.com, sauser@example.com, sauser-root"})))
    F.append(("v1 array items", lambda d: d.req("POST", c, who="admin", accept=J,
                                               form={"user_list[]": ["ann@example.com", "x\n801 555 1234", "a\nb", "josé"]})))
    F.append(("v1 hash list", lambda d: d.req("POST", c, who="admin", accept=J, form={"user_list[a]": "b"})))
    F.append(("v1 missing list", lambda d: d.req("POST", c, who="admin", accept=J)))
    for st in ("unique_id", "sis_user_id", "cc_path"):
        F.append((f"v2 {st}", lambda d, st=st: d.req("POST", c, who="admin", accept=J,
                                                    form={"v2": "true", "search_type": st, "user_list": mixed + ", INT-1, sisy2"})))
    F.append(("v2 missing list", lambda d: d.req("POST", c, who="admin", accept=J, form={"v2": "true", "search_type": "unique_id"})))
    F.append(("v2 cc_path teacher", lambda d: d.req("POST", c, who="t", accept=J,
                                                  form={"v2": "true", "search_type": "cc_path", "user_list": "shared@example.com, 8015551234"})))
    F.append(("v2 sis teacher", lambda d: d.req("POST", c, who="t", accept=J,
                                               form={"v2": "true", "search_type": "sis_user_id", "user_list": "SIS-1"})))
    F.append(("v2 bad search_type xhr", lambda d: d.req("POST", c, who="admin", accept=J, headers=XHR, form={"v2": "true", "user_list": "a"})))
    F.append(("v2 bad search_type", lambda d: d.req("POST", c, who="admin", accept=J, form={"v2": "true", "search_type": "x", "user_list": "a"})))
    F.append(("v1 hash list no ext", lambda d: d.req("POST", f"/courses/{s['c']}/user_lists", who="admin", accept=J, form={"user_list[a]": "b"})))
    F.append(("v1 xhr", lambda d: d.req("POST", c, who="t", accept=J, headers=XHR, form={"user_list": "sisy@example.com"})))
    F.append(("v1 anon no ext", lambda d: d.req("POST", f"/courses/{s['c']}/user_lists", accept=J, form={"user_list": "x"})))
    F.append(("v1 anon", lambda d: d.req("POST", c, accept=J, form={"user_list": "x"})))
    F.append(("v1 student refused", lambda d: d.req("POST", c, who="s1", accept=J, form={"user_list": "x"})))
    return F


def ulopen(s):
    c = f"/courses/{s['c']}/user_lists.json"
    lst = "new@example.com, NEW@example.com, sam@example.com, ghost"
    return [("v1 open course teacher", lambda d: d.req("POST", c, who="t", accept=J, form={"user_list": lst})),
            ("v1 open account admin", lambda d: d.req("POST", f"/accounts/{s['root']}/user_lists.json", who="admin", accept=J,
                                                       form={"user_list": lst}))]


SETS = {"a": a, "ul": ul, "ulopen": ulopen}


def sessions(s):
    flows = [case for case in a(s) if "remembered" in case[0] or "communication_update" in case[0]]
    for who in ("s1", None):
        for service in ("google_drive", "diigo", "google_docs_previews", "unknown", None):
            url = "/oauth" if service is None else f"/oauth?service={service}"
            flows.append((f"oauth {service} {who}", lambda d, url=url, who=who: d.req("GET", url, who=who)))
    flows.append(("oauth xhr", lambda d: d.req("GET", "/oauth?service=google_docs_previews", who="s1", headers=XHR)))
    for path in ("/profile/settings", "/profile"):
        for xhr in (False, True):
            flows.append((f"{path} remembered xhr={xhr}", lambda d, path=path, xhr=xhr: (
                remembered(d), d.req("GET", path, headers={**HTTPS, **(XHR if xhr else {})}))))
    path = "/profile/communication_update"
    form = {"user[send_scores_in_emails]": "true"}
    flows.extend([
        ("communication page defaults", lambda d: d.req("GET", "/profile/communication", who="vd")),
        ("communication page es floats", lambda d: d.req("GET", "/profile/communication", who="s2")),
        ("communication page twice", lambda d: [d.req("GET", "/profile/communication", who="s1") for _ in range(2)]),
        ("communication page anonymous", lambda d: d.req("GET", "/profile/communication")),
        ("communication update remembered", lambda d: (remembered(d), d.req(
            "PUT", path, form=form, headers={**HTTPS, "Referer": "https://www.example.com/profile/communication"}))),
        ("communication update anonymous", lambda d: d.req("PUT", path, form=form)),
        ("communication update other channel", lambda d: d.req(
            "PUT", path, who="admin", form={"channel_id": s["s1_cc"], "category": "due_date", "frequency": "daily"})),
        ("communication update own preferences", lambda d: d.req("PUT", path, who="s1", form=form, accept=J, headers=XHR)),
    ])
    return flows


SETS["sessions"] = sessions


def directory(s):
    flows = []
    account = f"/api/v1/accounts/{s['root']}/users"
    courses = f"/users/{s['admin']}/manageable_courses"
    editor = f"/api/v1/users/{s['s1']}/text_editor_preference"
    for sort in ("login_id", "sis_id", "integration_id"):
        for order in ("asc", "desc"):
            url = f"{account}?sort={sort}&order={order}&per_page=100"
            flows.append((f"{sort} {order}", lambda d, url=url: d.req("GET", url, who="admin", accept=J)))
    for term in ("s", "x" * 256, "é" * 150):
        flows.append((f"search {term[0]} length {len(term)}", lambda d, term=term: d.req(
            "GET", account + "?search_term=" + quote(term), who="admin", accept=J)))
    for val in ("invalid", None, "rce", ""):
        flows.append((f"editor {val!r}", lambda d, val=val: d.req(
            "PUT", editor, who="s1", accept=J, form={} if val is None else {"text_editor_preference": val})))
    for who in (None, "s2"):
        flows.extend([
            (f"directory refused {who}", lambda d, who=who: d.req("GET", account + "?sort=login_id", who=who, accept=J)),
            (f"editor refused {who}", lambda d, who=who: d.req("PUT", editor, who=who, accept=J, form={"text_editor_preference": "invalid"})),
            (f"courses refused {who}", lambda d, who=who: d.req("GET", courses, who=who, accept=J)),
        ])
    for suffix in ("", "?term=Sample", f"?current_course_id={s['c']}"):
        flows.append((f"courses {suffix}", lambda d, suffix=suffix: d.req("GET", courses + suffix, who="admin", accept=J)))
    return flows


SETS["directory"] = directory


def profiles(s):
    flows = []
    for path, who in (("/profile", "s1"), ("/profile/settings", "s1"), ("/profile/settings", "admin"),
                      (f"/about/{s['private_user']}", "s1"), (f"/about/{s['s1']}", "s2"),
                      (f"/about/{s['s2']}", "s1"), ("/profile/settings", None),
                      ("/services", "s1"), ("/services?service_type=DocumentService", "s1"),
                      ("/services?service_types=DocumentService,BookmarkService", "s1"),
                      ("/services?service_type=DocumentService", None),
                      ("/api/v1/users/self/profile?include[]=user_services", "s1")):
        flows.append((f"{path} as {who}", lambda d, path=path, who=who: d.req(
            "GET", path, who=who, **({"accept": J} if path.startswith(("/services", "/api/")) else {}))))
    path = f"/courses/{s['c']}/invite_users"
    for who in ("admin", "s2", None):
        flows.append((f"invite multiple matches {who}", lambda d, who=who: d.req(
            "POST", path, who=who, accept=J, json_body={"users": [{"email": "sam@example.com"}]})))
    for email in ("bad", "bad@ex.", "é@example.com", "a(b)@example.com"):
        flows.append((f"invite invalid {email}", lambda d, email=email: d.req(
            "POST", path, who="admin", accept=J, json_body={"users": [{"email": email}]})))
    for name in ("Ángela García", 12, False, "   "):
        flows.append((f"invite name {name!r}", lambda d, name=name: d.req(
            "POST", path, who="admin", accept=J, json_body={"users": [{"email": "new@example.com", "name": name}]})))
    return flows


def student_profiles(s):
    def visit(d, path):
        d.req("POST", f"/courses/{s['c']}/student_view", form={}, who="s1")
        d.req("GET", path, who="s1")

    return [(f"student view {key}", lambda d, key=key: visit(d, f"/courses/{s['c']}/users/{s[key]}"))
            for key in ("s1", "s2", "student_view")] + [
        (f"student view {path}", lambda d, path=path: visit(d, path))
        for path in ("/profile", "/profile/settings", f"/about/{s['s1']}")
    ]


SETS["student_profiles"] = student_profiles
SETS["profiles"] = profiles
SETS["localized"] = lambda s: [flow for flow in profiles(s) if flow[0].startswith(("/profile", "/about", "/api/", "/services"))]


def update(s):
    flows = []
    for field, value in (("show_user_services", "1"), ("show_user_services", "off"), ("avatar_image", ""),
                         ("gender", "female"), ("pronunciation", "Sam"), ("birthdate", "1980-03-04"), ("bio", "test")):
        flows.append((f"update {field} {value}", lambda d, field=field, value=value: d.req(
            "PUT", "/profile", who="s1", headers=XHR, accept=J, form={f"user[{field}]": value})))
    flows.append(("update avatar locked", lambda d: d.req(
        "PUT", "/profile", who="s2", form={"user[avatar_image]": "none"})))
    for who in (None, "s2", "s1"):
        flows.append((f"calendar no uuid {who}", lambda d, who=who: d.req("GET", "/api/v1/users/self/profile", who=who, accept=J)))
    for old_password in ("test-password", "wrong", "password123"):
        flows.append((f"update password {old_password}", lambda d, old_password=old_password: d.req(
            "PUT", "/profile", who="s1", headers=XHR, accept=J,
            form={"pseudonym[password_id]": s["s1_p"], "pseudonym[change_password]": "1", "pseudonym[old_password]": old_password,
                  "pseudonym[password]": "changed-password", "pseudonym[password_confirmation]": "changed-password"})))
    for headers in (XHR, {}):
        flows.append((f"update missing pseudonym xhr={bool(headers)}", lambda d, headers=headers: d.req(
            "PUT", "/profile", who="s1", headers=headers,
            form={"pseudonym[password_id]": s["s2_p"], "pseudonym[change_password]": "1", "user[short_name]": "Before error"})))
    for login in ("new@example.com", "sue@example.com", "", "x" * 101):
        flows.append((f"update login id {login[:16]}", lambda d, login=login: d.req(
            "PUT", "/profile", who="s1", headers=XHR, accept=J,
            form={"pseudonym[password_id]": s["s1_p"], "pseudonym[change_password]": "1", "pseudonym[old_password]": "password123",
                  "pseudonym[password]": "changed-password", "pseudonym[password_confirmation]": "changed-password",
                  "pseudonym[unique_id]": login})))
    flows.append(("update login id ignored", lambda d: d.req(
        "PUT", "/profile", who="s1", form={"pseudonym[unique_id]": "ignored"})))
    flows.append(("update anonymous", lambda d: d.req("PUT", "/profile", form={"user[show_user_services]": "1"})))
    return flows


SETS["update"] = update


def k5(s):
    flows = []
    for path in ("/api/v1/show_k5_dashboard", "/api/v1/users/self/profile"):
        for who, cookie in ((None, None), ("s1", None), ("s2", None), ("s2", s["s1"]), ("s2", -1)):
            headers = {"Cookie": f"k5_observed_user_for_{s['s2']}={cookie}"} if cookie else {}
            flows.append((f"k5 {path} {who} {cookie}", lambda d, path=path, who=who, h=headers: d.req(
                "GET", path, who=who, accept=J, headers=h)))
    return flows


SETS["k5"] = k5


def links(s):
    flows = []
    base = f"/api/v1/users/{s['s2']}/observees"
    for who in ("admin", "s2", "s1", None):
        for method in ("PUT", "DELETE"):
            flows.append((f"link {method} {who}", lambda d, who=who, method=method: d.req(
                method, f"{base}/{s['s1']}", who=who, accept=J)))
        flows.append((f"pair {who}", lambda d, who=who: d.req(
            "POST", base, who=who, accept=J, form={"pairing_code": s["pairing_code"]})))
        flows.append((f"observees include {who}", lambda d, who=who: d.req(
            "GET", base + "?include[]=uuid&include[]=lti_id&include[]=avatar_url", who=who, accept=J)))
        flows.append((f"observers include {who}", lambda d, who=who: d.req(
            "GET", f"/api/v1/users/{s['s1']}/observers?include[]=uuid&include[]=lti_id&include[]=avatar_url", who=who, accept=J)))
        flows.append((f"clear cache {who}", lambda d, who=who: d.req(
            "POST", f"/api/v1/users/{s['s1']}/clear_cache", who=who, accept=J)))
    for kind in ("active", "cluster", "expired", "invalid"):
        flows.append((f"observe token {kind}", lambda d, kind=kind: d.req(
            "POST", base, token="observer_auth", accept=J, form={"access_token": s.get(kind + "_access", "missing")})))
    for password in ("password123", "wrong"):
        flows.append((f"observe credentials {password}", lambda d, password=password: d.req(
            "POST", base, who="s2", accept=J, form={"observee[unique_id]": "sam@example.com", "observee[password]": password})))
    return flows


SETS["links"] = SETS["linked"] = links


def alerts(s):
    flows = []
    base = f"/api/v1/users/{s['s2']}/observer_alerts"
    for who in ("s2", "s1", None):
        flows.append((f"alerts {who}", lambda d, who=who: d.req("GET", f"{base}/{s['s1']}", who=who, accept=J)))
        for context, alert in s["alerts"].items():
            flows.append((f"read {context} {who}", lambda d, who=who, alert=alert: d.req(
                "PUT", f"{base}/{alert}/read", who=who, accept=J)))
    return flows


SETS["alerts"] = SETS["orphan"] = alerts


def noemail(s):
    return [(f"missing email {who}", lambda d, who=who: d.req("GET", "/profile/settings", who=who))
            for who in ("s1", "s2", None)]


SETS["noemail"] = noemail


def avatars(s):
    flows = []
    target = f"/api/v1/users/{s['s1']}"
    for who in ("s1", "s2", "admin", None):
        for path in (target + "/avatars", "/profile/profile_pictures"):
            flows.append((f"avatars {path} {who}", lambda d, path=path, who=who: d.req("GET", path, who=who, accept=J, headers=XHR)))
    for kind in ("gravatar", "attachment", "no_pic", "invalid"):
        def change(d, kind=kind):
            _, _, body = d.req("GET", target + "/avatars", who="s1", accept=J)
            images = json.loads(body)
            assert [a["type"] for a in images] == ["gravatar", "attachment", "attachment", "no_pic"]
            token = next((a["token"] for a in images if a["type"] == kind), "invalid")
            d.req("PUT", target, who="s1", accept=J, form={"user[avatar][token]": token})
        flows.append((f"avatar change {kind}", change))
    for url in ("https://cdn.example.org/a", "https://cdn.instructure.com/b", "https://pictures.example.org/a"):
        flows.append((f"external avatar {url}", lambda d, url=url: d.req(
            "PUT", target, who="s1", accept=J, form={"user[avatar][url]": url})))
    return flows


SETS["avatars"] = avatars


def forms(s):
    flows = []
    for who in ("admin", "s1", None):
        for path in ("/register", "/register_from_website?user[initial_enrollment_type]=observer", "/users/new",
                     f"/accounts/{s['root']}/users/new", "/users/new?user[initial_enrollment_type]=teacher"):
            flows.append((f"registration {path} {who}", lambda d, who=who, path=path: d.req("GET", path, who=who)))
    return flows


def pending(s):
    flows = []
    path = f"/api/v1/accounts/{s['root']}/users"
    for who in ("admin", "s2", None):
        for name in ("waiting", "approval", "sam"):
            for skip in (False, True):
                payload = {"user[name]": "Updated Name", "pseudonym[unique_id]": f"{name}@example.com",
                           "user[terms_of_use]": "1", "user[skip_registration]": "1" if skip else "0"}
                flows.append((f"pending {name} {skip} {who}", lambda d, who=who, payload=payload: d.req(
                    "POST", path, who=who, accept=J, form=payload)))
    return flows


SETS["pending"] = pending


def signup(s):
    flows = []
    path = f"/api/v1/accounts/{s['root']}/users"
    base = {"pseudonym[unique_id]": "newstudent@example.com", "user[name]": "New Student",
            "user[terms_of_use]": "1", "user[accepted_terms]": "1"}
    for who in (None, "s2", "admin"):
        for code in ("open", "full", "ended", "missing"):
            flows.append((f"enroll {code} {who}", lambda d, who=who, code=code: d.req(
                "POST", path, who=who, accept=J, form={**base, "self_enrollment": "1", "user[self_enrollment_code]": code})))
        for valid in (True, False):
            flows.append((f"create observer {valid} {who}", lambda d, who=who, valid=valid: d.req(
                "POST", path, who=who, accept=J, form={**base, "user[initial_enrollment_type]": "observer",
                    "observee[unique_id]": "sam@example.com", "pairing_code[code]": s["code"] if valid else "wrong"})))
    return flows


SETS["signup"] = signup


def notify(s):
    flows = []
    path = f"/api/v1/accounts/{s['root']}/users"
    base = {"pseudonym[unique_id]": "notify@example.com", "user[name]": "A & B",
            "user[terms_of_use]": "1", "pseudonym[send_confirmation]": "1"}
    for kind, params in (
        ("register", {}), ("registered", {"user[skip_registration]": "1"}),
        ("self", {"pseudonym[force_self_registration]": "1"}),
        ("merge", {"pseudonym[send_confirmation]": "0", "communication_channel[address]": "sam@example.com"}),
        ("skip", {"communication_channel[skip_confirmation]": "1"}),
        ("sms", {"communication_channel[type]": "sms", "communication_channel[address]": "+15555551111"}),
    ):
        flows.append((f"notify {kind}", lambda d, params=params: d.req(
            "POST", path, who="admin", accept=J, form={**base, **params})))
    for who in (None, "s2"):
        flows.append((f"notify registration {who}", lambda d, who=who: d.req("POST", path, who=who, accept=J, form=base)))
    return flows


SETS["notify"] = notify


def create(s):
    flows = forms(s)
    path = f"/api/v1/accounts/{s['root']}/users"
    base = {"pseudonym[unique_id]": "new@example.com", "user[name]": "New User"}
    for key, values in (
        ("communication_channel[type]", ("slack", "twitter", "push", "personal_email", "other")),
        ("communication_channel[confirmation_redirect]", ("https://example.org/registered", "invalid")),
        ("user[show_user_services]", ("1", "off")), ("user[subscribe_to_emails]", ("1", "off")),
        ("user[avatar_image]", ("",)), ("user[bio]", ("some text",)),
        ("pseudonym[integration_id]", ("external", "taken", "x" * 256)),
        ("pseudonym[authentication_provider_id]", ("canvas",)),
    ):
        for val in values:
            flows.append((f"create {key} {val[:16]}", lambda d, key=key, val=val: d.req(
                "POST", path, who="admin", accept=J, form={**base, key: val})))
    for destination in ("/dashboard", "not a url", "http://www.example.com/profile/settings?session_token=old&x=1#here",
                        "http://www.example.com/courses/2", "http://www.example.com/users/1/not_a_route",
                        "https://www.example.com/dashboard", "http://other.example.com/dashboard"):
        flows.append((f"destination {destination}", lambda d, destination=destination: d.req(
            "POST", path, who="admin", accept=J, form={**base, "pseudonym[password]": "new_password_123",
                                                        "destination": destination})))
    for who in ("admin", "s2", None):
        flows.append((f"create other root {who}", lambda d, who=who: d.req(
            "POST", f"/api/v1/accounts/{s['other']}/users", who=who, accept=J, form=base)))
    for who in ("s2", None):
        flows.append((f"create denied {who}", lambda d, who=who: d.req(
            "POST", path, who=who, accept=J, form={**base, "pseudonym[integration_id]": "taken"})))
        flows.append((f"missing required password {who}", lambda d, who=who: d.req(
            "POST", path, who=who, accept=J, form={**base, "self_enrollment": "1", "pseudonym_type": "username"})))
    return flows


SETS["forms"] = create
SETS["limited"] = forms
SETS["closed"] = forms


def pages(s):
    flows = []
    for who in ("s1", "admin", None):
        flows.append((f"course mp4 {who}", lambda d, who=who: d.req(
            "GET", f"/courses/{s['c']}/media_download.mp4?entryId=someMediaId", who=who)))
    root = f"/users/{s['s1']}/messages"
    teacher = f"/users/{s['admin']}/teacher_activity"
    for who in ("admin", "s2", None):
        for path in (root, root + f"/{s['report']}", teacher + f"/course/{s['c']}",
                     teacher + f"/student/{s['s1']}", "/grades"):
            flows.append((f"page {path} {who}", lambda d, path=path, who=who: d.req("GET", path, who=who)))
        flows.append((f"html message {who}", lambda d, who=who: d.req("GET", root + f"/{s['report']}/html_message", who=who)))
        for dates in ("start_time=2030-01-01", "start_time=2020-01-01&end_time=2019-01-01", "end_time=2020-01-01"):
            for api in (True, False):
                url = ("/api/v1" if api else "") + f"/users/{s['s1']}/page_views?{dates}"
                flows.append((f"views {url} {who}", lambda d, url=url, who=who, api=api: d.req(
                    "GET", url, who=who, accept=J if api else "text/html")))
    for key, value in (("course_id", s["c"]), ("group_id", s["group"]), ("course_id", 999999), ("group_id", 999999)):
        for who in ("admin", "s2", None):
            path = f"/users/{s['s1']}?{key}={value}"
            flows.append((f"context {path} {who}", lambda d, path=path, who=who: d.req("GET", path, who=who)))
    for query in ("", "sort=username", "sort=id", "sort=login_id", "sort=last_login", "sort=email",
                  "uuids[]=missing", "role_filter_id=3", "enrollment_type=student", "enrollment_type=bogus",
                  "temporary_enrollment_providers=true", "temporary_enrollment_recipients=true", "search_term=Sam&sort=name"):
        path = f"/api/v1/accounts/{s['root']}/users?include_deleted_users=true&{query}"
        flows.append((f"deleted {query}", lambda d, path=path: d.req("GET", path, who="admin", accept=J)))
    for account in (s["root"], 999999):
        flows.append((f"account query {account}", lambda d, account=account: d.req(
            "GET", f"/users/{s['s1']}?account_id={account}", who="admin")))
    for page in ("1", "2&foo=bar", "3", "4", "invalid", "0"):
        flows.append((f"messages page {page}", lambda d, page=page: d.req("GET", f"{root}?page={page}", who="admin")))
    for route in (f"/users/{s['s2']}/teacher_activity/course/{s['c']}", teacher + f"/student/{s['s2']}"):
        for ref in ("", "/dashboard"):
            flows.append((f"report redirect {route} {ref}", lambda d, route=route, ref=ref: d.req(
                "GET", route, who="admin", headers={"Referer": ref})))
    return flows


SETS["pages"] = pages


def confirm(s):
    flows = []
    xhr = {"X-Requested-With": "XMLHttpRequest"}
    for label in ("s1", "s2"):
        base = f"/confirmations/{s[label]}/re_send"
        for key in ("email", "email_pending", "sms_pending", "slack_pending"):
            path = f"{base}/{s[label + '_' + key]}"
            flows.append((f"resend {label} {key}", lambda d, path=path: d.req(
                "POST", path, who="admin", headers=xhr, accept=J)))
        for who in ("admin", "s2", None):
            enrollment = s["invited" if label == "s1" else "active"]
            flows.append((f"resend enrolled {label} {who}", lambda d, base=base, who=who, enrollment=enrollment: d.req(
                "POST", base, who=who, headers=xhr, accept=J, form={"enrollment_id": enrollment})))
    for who in ("admin", "s1", None):
        flows.append((f"resend registration {who}", lambda d, who=who: d.req(
            "POST", f"/confirmations/{s['preg']}/re_send", who=who, headers=xhr, accept=J, form={"enrollment_id": s["pre_invited"]})))
    for key in ("retired", "missing", "duplicate", "create"):
        for who in ("admin", "s2", None):
            path = f"/confirmations/{s['s1']}/re_send/{s[key]}"
            flows.append((f"resend {key} {who}", lambda d, who=who, path=path: d.req(
                "POST", path, who=who, headers=xhr, accept=J)))
    return flows


SETS["confirm"] = confirm


def ownership(s):
    flows = []
    for source, target in (("s1", "s2"), ("s2", "s1"), ("s1", "first"), ("gone", "second"), ("historical", "first")):
        path = f"/api/v1/users/{s[source]}/merge_into/{s[target]}"
        flows.append((f"combine {source} {target}", lambda d, path=path: d.req("PUT", path, who="admin", accept=J)))
    for sources in (("first", "second"), ("historical",), ("gone",)):
        def restore_users(d, sources=sources):
            for source in sources:
                d.req("PUT", f"/api/v1/users/{s[source]}/merge_into/{s['s2']}", who="admin", accept=J)
            d.req("POST", f"/api/v1/users/{s['s2']}/split", who="admin", accept=J)
        flows.append((f"split {' '.join(sources)}", restore_users))
    for who in (None, "s1"):
        flows.append((f"combine denied {who}", lambda d, who=who: d.req(
            "PUT", f"/api/v1/users/{s['s1']}/merge_into/{s['s2']}", who=who, accept=J)))
    return flows


SETS["ownership"] = ownership


def combine(s):
    flows = []
    for source, target in (("avatar", "s2"), ("fake", "s2"), ("s1", "s2"), ("s1", "pending"),
                           ("s1", "retired"), ("pending", "s2"), ("pending", "retired")):
        path = f"/api/v1/users/{s[source]}/merge_into/{s[target]}"
        split = f"/api/v1/users/{s[target]}/split"
        flows.append((f"combine {source} {target}", lambda d, path=path: d.req("PUT", path, who="admin", accept=J)))
        if source != "fake":
            def roundtrip(d, path=path, split=split):
                d.req("PUT", path, who="admin", accept=J)
                d.req("POST", split, who="admin", accept=J)
            flows.append((f"split {source} {target}", roundtrip))
    return flows


SETS["combine"] = combine


def merged(s):
    flows = []
    for who in ("admin", "s2", None):
        for target in ("gone", "kept"):
            flows.append((f"merged {target} {who}", lambda d, who=who, target=target: d.req(
                "GET", f"/api/v1/users/{s[target]}?include[]=avatar_state", who=who, accept=J)))
        flows.append((f"destroy {who}", lambda d, who=who: d.req(
            "DELETE", f"/api/v1/users/{s['s1']}", who=who, accept=J)))
    return flows


SETS["merged"] = merged


def mail(s):
    flows = [case for case in a(s) if "email" in case[0]]
    for domain in ("localhost", "missing", "unknown.example.com", str(s["root"])):
        path = f"/api/v1/users/{s['s1']}/merge_into/accounts/{domain}/users/{s['s2']}"
        for who in ("admin", "s2", None):
            flows.append((f"merge into {domain} {who}", lambda d, path=path, who=who: d.req("PUT", path, who=who, accept=J)))
    for address in ("a(x)@b", "alex@[127.0.0.1]", "é@example.com", '"quoted @local"@example.com', ["skip"], None, False):
        flows.append((f"api update {address!r}", lambda d, address=address: d.req(
            "PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"email": address}})))
    for address in ("a(x)@b", "alex@[127.0.0.1]", "é@example.com", '"quoted @local"@example.com'):
        flows.append((f"api create {address}", lambda d, address=address: d.req(
            "POST", f"/api/v1/accounts/{s['root']}/users", who="admin", accept=J,
            form={"user[name]": "Sophie", "pseudonym[unique_id]": "other@localhost", "communication_channel[address]": address})))
        flows.append((f"channel {address}", lambda d, address=address: d.req(
            "POST", f"/api/v1/users/{s['s1']}/communication_channels", who="admin", accept=J,
            form={"communication_channel[type]": "email", "communication_channel[address]": address, "skip_confirmation": "true"})))
    for who in (None, "admin"):
        flows.append((f"register invalid {who}", lambda d, who=who: d.req(
            "GET", "/register/" + s["invalid_code"], who=who)))
    return flows


SETS["mail"] = mail


def reactivate(s):
    flows = []
    url = f"/api/v1/accounts/{s['root']}/users"
    for who in ("admin", "s2", None):
        for unique, pw, skip in (("test@example.com", "password123", True), ("sam@example.com", "password123", True),
                                 ("newlogin", "password123", False), ("other@example.com", "password123", False),
                                 ("sue@example.com", "password123", True), ("newlogin", "x", True)):
            data = {"enable_sis_reactivation": "1", "user": {"name": "Test User", "skip_registration": skip},
                    "pseudonym": {"unique_id": unique, "password": pw, "sis_user_id": "reactivate"},
                    "communication_channel": {"skip_confirmation": skip}}
            flows.append((f"sis {who} {unique} skip={skip}", lambda d, who=who, data=data: d.req(
                "POST", url, who=who, accept=J, json_body=data)))
    return flows


SETS["reactivate"] = reactivate


def records(s):
    flows = []
    for source, target in (("dept", "other"), ("dept", "s2"), ("s1", "other"), ("s1", "s2"), ("s2", "s1")):
        path = f"/api/v1/users/{s[source]}/merge_into/{s[target]}"
        flows.append((f"combine {source} {target}", lambda d, path=path: d.req("PUT", path, who="admin", accept=J)))

        def split(d, path=path, target=target):
            d.req("PUT", path, who="admin", accept=J)
            d.req("POST", f"/api/v1/users/{s[target]}/split", who="admin", accept=J)
        flows.append((f"split {source} {target}", split))
    return flows


SETS["records"] = records


def observation_merges(s):
    flows = []
    for source, target in (("s1", "s2"), ("s2", "s1"), ("s1", "other"), ("other", "s2"), ("dup", "gone")):
        path = f"/api/v1/users/{s[source]}/merge_into/{s[target]}"
        flows.append((f"combine {source} {target}", lambda d, path=path: d.req("PUT", path, who="admin", accept=J)))

        def split(d, path=path, target=target):
            d.req("PUT", path, who="admin", accept=J)
            d.req("POST", f"/api/v1/users/{s[target]}/split", who="admin", accept=J)
        flows.append((f"split {source} {target}", split))
    return flows


SETS["observation_merges"] = observation_merges
