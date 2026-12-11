"""Gate 1 flows for wave 22 users/profile."""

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
