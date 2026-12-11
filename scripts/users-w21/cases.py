"""Gate 1 flows for wave 21 users/dashboard."""

J = "application/json"
XHR = {"X-Requested-With": "XMLHttpRequest"}

def prof_upd(s):
    F = []
    # HTML form submission (cp20-proxied hit!) — follow 302 to verify flash message in cookie
    F.append(("put html short_name", lambda d: (d.req("PUT", "/profile", who="s1", form={"user[short_name]": "Cody"}), d.req("GET", "/profile/settings", who="s1"))))
    F.append(("post _method=put html", lambda d: d.req("POST", "/profile", who="s1", form={"_method": "put", "user[short_name]": "Cody2"})))
    F.append(("put html users_can_edit_name=false", lambda d: d.req("PUT", "/profile", who="ne", form={"user[short_name]": "JT"})))
    F.append(("put html blank name", lambda d: d.req("PUT", "/profile", who="s1", form={"user[name]": ""})))
    F.append(("put html name=User", lambda d: d.req("PUT", "/profile", who="s1", form={"user[name]": "User"})))
    F.append(("put html long name 204", lambda d: d.req("PUT", "/profile", who="s1", form={"user[name]": "a" * 256})))
    F.append(("put html bad locale", lambda d: d.req("PUT", "/profile", who="s1", form={"user[locale]": "xx-nope"})))
    F.append(("put html bad old pw", lambda d: d.req("PUT", "/profile", who="s1", form={"pseudonym[password_id]": str(s["s1_ps"]), "pseudonym[change_password]": "1", "pseudonym[old_password]": "wrong", "pseudonym[password]": "newpass123", "pseudonym[password_confirmation]": "newpass123"})))
    F.append(("put html pw mismatch", lambda d: d.req("PUT", "/profile", who="s1", form={"pseudonym[password_id]": str(s["s1_ps"]), "pseudonym[change_password]": "1", "pseudonym[old_password]": "password123", "pseudonym[password]": "newpass123", "pseudonym[password_confirmation]": "other123"})))
    F.append(("put html pw change", lambda d: d.req("PUT", "/profile", who="s1", form={"pseudonym[password_id]": str(s["s1_ps"]), "pseudonym[change_password]": "1", "pseudonym[old_password]": "password123", "pseudonym[password]": "newpass123", "pseudonym[password_confirmation]": "newpass123"})))
    # JSON non-XHR & XHR
    F.append(("put json non-xhr attachment", lambda d: d.req("PUT", "/profile", who="s1", accept=J, form={"user[short_name]": "Sammy"})))
    F.append(("put json xhr attachment", lambda d: d.req("PUT", "/profile", who="s1", accept=J, headers=XHR, form={"user[short_name]": "Sammy2"})))
    F.append(("put json xhr gravatar", lambda d: d.req("PUT", "/profile", who="s2", accept=J, headers=XHR, form={"user[short_name]": "Suzy"})))
    F.append(("put json xhr long name", lambda d: d.req("PUT", "/profile", who="s1", accept=J, headers=XHR, form={"user[name]": "a" * 256})))
    F.append(("put json xhr bad locale", lambda d: d.req("PUT", "/profile", who="s1", accept=J, headers=XHR, form={"user[locale]": "xx-nope"})))
    # Auth / refusal
    F.append(("put html anon", lambda d: d.req("PUT", "/profile", form={"user[short_name]": "No"})))
    F.append(("put json fake student", lambda d: d.req("PUT", "/profile", who="fake", accept=J, headers=XHR, form={"user[short_name]": "No"})))
    return F

def show_w21(s):
    F = []
    # Cross-account enrollment visibility (sub_b admin viewing s1 enrolled in sub_a and sub_b)
    F.append(("show s1 as sub_b_admin", lambda d: d.req("GET", f"/users/{s['s1']}", who="sub_b_admin")))
    F.append(("show s1 in sub_b as sub_b_admin", lambda d: d.req("GET", f"/accounts/{s['sub_b']}/users/{s['s1']}", who="sub_b_admin")))
    # Root admin & site admin viewing s1 (SSO, other-root, avatars, observer no login, password policy, K5 friendly_name, MFA, session termination)
    F.append(("show s1 as admin", lambda d: d.req("GET", f"/users/{s['s1']}", who="admin")))
    F.append(("show s1 as sa", lambda d: d.req("GET", f"/users/{s['s1']}", who="sa")))
    F.append(("show s1 as self", lambda d: d.req("GET", f"/users/{s['s1']}", who="s1")))
    # Temporary & linked observer enrollments on s2
    F.append(("show s2 as admin", lambda d: d.req("GET", f"/users/{s['s2']}", who="admin")))
    F.append(("show s2 as self", lambda d: d.req("GET", f"/users/{s['s2']}", who="s2")))
    # Fake student enrollment
    F.append(("show fake as admin", lambda d: d.req("GET", f"/users/{s['fake']}", who="admin")))
    # Deleted user merged into s1 (404 + merged_into_user banner)
    F.append(("show deleted merged as admin", lambda d: d.req("GET", f"/users/{s['del_u']}", who="admin")))
    F.append(("show deleted merged in root include_deleted as admin", lambda d: d.req("GET", f"/accounts/{s['root']}/users/{s['del_u']}?include_deleted_users=true", who="admin")))
    # Unauthorized & logged out
    F.append(("show s1 as s2 (unauth)", lambda d: d.req("GET", f"/users/{s['s1']}", who="s2")))
    F.append(("show s1 as anon", lambda d: d.req("GET", f"/users/{s['s1']}", who=None)))
    return F

def unreg_w21(s):
    F = []
    # GET /oauth_success
    F.append(("oauth_success missing token as s1", lambda d: d.req("GET", "/oauth_success", who="s1")))
    F.append(("oauth_success missing token anon", lambda d: d.req("GET", "/oauth_success", who=None)))
    F.append(("oauth_success ok as s1", lambda d: d.req("GET", "/oauth_success?oauth_token=tok_ok&service=google", who="s1")))
    F.append(("oauth_success other user as s1", lambda d: d.req("GET", "/oauth_success?oauth_token=tok_other_user&service=google", who="s1")))
    F.append(("oauth_success other host anon", lambda d: d.req("GET", "/oauth_success?oauth_token=tok_host&service=google", who=None)))

    # POST /api/v1/users/:user_id/content_shares/:id/add_users
    base_cs = f"/api/v1/users/{s['s1']}/content_shares/{s['sent']}/add_users"
    F.append(("cs add_users ok", lambda d: d.req("POST", base_cs, who="s1", accept=J, form={"receiver_ids[]": [str(s["s3"])]})))
    F.append(("cs add_users dup + new", lambda d: d.req("POST", base_cs, who="s1", accept=J, form={"receiver_ids[]": [str(s["s2"]), str(s["s3"])]})))
    F.append(("cs add_users received share 400", lambda d: d.req("POST", f"/api/v1/users/{s['s2']}/content_shares/{s['rec']}/add_users", who="s2", accept=J, form={"receiver_ids[]": [str(s["s3"])]})))
    F.append(("cs add_users other user 403", lambda d: d.req("POST", base_cs, who="s2", accept=J, form={"receiver_ids[]": [str(s["s3"])]})))
    F.append(("cs add_users invalid receiver 400", lambda d: d.req("POST", base_cs, who="s1", accept=J, form={"receiver_ids[]": ["999999"]})))
    F.append(("cs add_users anon 401", lambda d: d.req("POST", base_cs, who=None, accept=J, form={"receiver_ids[]": [str(s["s3"])]})))

    # Career experience routes
    cr = {"X-Canvas-Test-Domain-Root-Account": str(s["croot"])}
    F.append(("career summary unaffiliated", lambda d: d.req("GET", "/api/v1/career/experience_summary", who="s1", accept=J)))
    F.append(("career summary dual user", lambda d: d.req("GET", "/api/v1/career/experience_summary", who="cu", accept=J, headers=cr)))
    F.append(("career summary lp user", lambda d: d.req("GET", "/api/v1/career/experience_summary", who="lp", accept=J, headers=cr)))
    F.append(("career summary anon", lambda d: d.req("GET", "/api/v1/career/experience_summary", who=None, accept=J, headers=cr)))
    F.append(("career switch_exp json", lambda d: [
        d.req("POST", "/api/v1/career/switch_experience", who="cu", accept=J, headers=cr, form={"experience": "career"}),
        d.req("GET", "/api/v1/career/experience_summary", who="cu", accept=J, headers=cr),
    ]))
    F.append(("career switch_exp invalid", lambda d: d.req("POST", "/api/v1/career/switch_experience", who="cu", accept=J, headers=cr, form={"experience": "nope"})))
    F.append(("career switch_exp web html", lambda d: d.req("POST", "/career/switch_experience", who="cu", headers=cr, form={"experience": "academic"})))
    F.append(("career switch_role json", lambda d: d.req("POST", "/api/v1/career/switch_role", who="cu", accept=J, headers=cr, form={"role": "learner"})))
    F.append(("career switch_role invalid", lambda d: d.req("POST", "/api/v1/career/switch_role", who="cu", accept=J, headers=cr, form={"role": "bad"})))

    # POST /users/:user_id/messages
    F.append(("messages#create sa bad tag", lambda d: d.req("POST", f"/users/{s['s1']}/messages", who="sa", form={"secure_id": "deadbeef", "message_id": "9999", "subject": "Hi", "from": "a@b.com", "message": "hello"})))
    F.append(("messages#create non-sa 401", lambda d: d.req("POST", f"/users/{s['s1']}/messages", who="s1", form={"secure_id": "deadbeef", "message_id": "1"})))
    F.append(("messages#create anon", lambda d: d.req("POST", f"/users/{s['s1']}/messages", who=None, form={"secure_id": "deadbeef", "message_id": "1"})))
    return F

def c1_w21(s):
    F = []
    # prefs.rs: high_contrast custom colors, mobile_settings, invalid text_editor_preference
    F.append(("colors high_contrast", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}/colors", who="s1", accept=J)))
    F.append(("color one high_contrast", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}/colors/course_{s['c']}", who="s1", accept=J)))
    F.append(("set_color high_contrast", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}/colors/course_{s['c']}", who="s1", accept=J, form={"hexcode": "#ffcc00"})))
    F.append(("settings mobile_settings", lambda d: d.req("GET", "/api/v1/users/self/settings?include[]=mobile_settings", who="s1", accept=J)))
    F.append(("text_editor invalid 422", lambda d: d.req("PUT", "/api/v1/users/self/text_editor_preference", who="s1", accept=J, form={"text_editor_preference": "bogus"})))
    F.append(("text_editor missing 422", lambda d: d.req("PUT", "/api/v1/users/self/text_editor_preference", who="s1", accept=J)))
    # notifications.rs: missing params
    cc = s["cc1"]
    F.append(("notif update missing freq", lambda d: d.req("PUT", f"/api/v1/users/self/communication_channels/{cc}/notification_preferences/due_date", who="s1", accept=J, json_body={"notification_preferences": {}})))
    F.append(("notif update missing param", lambda d: d.req("PUT", f"/api/v1/users/self/communication_channels/{cc}/notification_preferences/due_date", who="s1", accept=J, json_body={})))
    F.append(("notif update_all missing param", lambda d: d.req("PUT", f"/api/v1/users/self/communication_channels/{cc}/notification_preferences", who="s1", accept=J, json_body={})))
    F.append(("notif update_all hash missing freq", lambda d: d.req("PUT", f"/api/v1/users/self/communication_channels/{cc}/notification_preferences", who="s1", accept=J, json_body={"notification_preferences": {"due_date": {}}})))
    F.append(("notif update_all list missing notif", lambda d: d.req("PUT", f"/api/v1/users/self/communication_channels/{cc}/notification_preferences", who="s1", accept=J, json_body={"notification_preferences": [{"frequency": "daily"}]})))
    # w16_routes.rs: toggle_disable_inbox
    F.append(("toggle_disable_inbox with email", lambda d: d.req("POST", "/profile/toggle_disable_inbox", who="s1", accept=J, headers=XHR, form={"user[disable_inbox]": "true"})))
    F.append(("toggle_disable_inbox missing user", lambda d: d.req("POST", "/profile/toggle_disable_inbox", who="s1", accept=J, headers=XHR)))
    # w16_b2.rs: communication_update & admin_split
    F.append(("comm_update missing channel", lambda d: d.req("PUT", "/profile/communication_update", who="s1", accept=J, headers=XHR)))
    F.append(("comm_update missing category", lambda d: d.req("PUT", "/profile/communication_update", who="s1", accept=J, headers=XHR, form={"channel_id": str(cc)})))
    F.append(("comm_update invalid freq xhr", lambda d: d.req("PUT", "/profile/communication_update", who="s1", accept=J, headers=XHR, form={"channel_id": str(cc), "category": "due_date", "frequency": "bogus"})))
    F.append(("admin_split merge_data + avatar", lambda d: d.req("GET", f"/users/{s['s1']}/admin_split", who="admin")))
    # fuc_tail3.rs: update_profile HTML, links, delete_links, user_services, pronunciation, validation
    F.append(("update_profile html", lambda d: d.req("PUT", "/profile/update_profile", who="s1", form={"user[short_name]": "SamH", "user_profile[title]": "Prof", "user_profile[pronunciation]": "sam-ee"})))
    F.append(("update_profile links + services", lambda d: d.req("PUT", "/profile/update_profile", who="s1", accept=J, headers=XHR, form={"link_urls[]": ["https://canvas.example.com", "not a url"], "link_titles[]": ["Canvas", "Bad"], "user_services[twitter]": "1"})))
    F.append(("update_profile delete_links", lambda d: d.req("PUT", "/profile/update_profile", who="s1", accept=J, headers=XHR, form={"delete_links": "1"})))
    F.append(("update_profile invalid title json", lambda d: d.req("PUT", "/profile/update_profile", who="s1", accept=J, headers=XHR, form={"user_profile[title]": "x" * 256})))
    F.append(("update_profile invalid title html", lambda d: d.req("PUT", "/profile/update_profile", who="s1", form={"user_profile[title]": "x" * 256})))
    # pages.rs / cards.rs / page_views.rs / planner.rs cleanups
    F.append(("content_shares student 404", lambda d: d.req("GET", "/profile/content_shares", who="s1")))
    F.append(("admin_merge unauth", lambda d: d.req("GET", f"/users/{s['s2']}/admin_merge", who="s1")))
    F.append(("messages unauth", lambda d: d.req("GET", f"/users/{s['s1']}/messages", who="s1")))
    F.append(("dashboard high_contrast colors", lambda d: d.req("GET", "/", who="s1")))
    F.append(("dashboard_positions non-hash", lambda d: d.req("PUT", "/api/v1/users/self/dashboard_positions", who="s1", accept=J, json_body={"dashboard_positions": "bad"})))
    F.append(("planner_note bad todo_date", lambda d: d.req("POST", "/api/v1/planner_notes", who="s1", accept=J, json_body={"title": "N", "todo_date": "not-a-date"})))
    return F

def d_w21(s):
    F = []
    # profile_settings.rs: /about/self, pronunciation, instui_nav, pending token, bouncing msg
    F.append(("about self", lambda d: d.req("GET", "/about/self", who="s1")))
    F.append(("about other pronunciation", lambda d: d.req("GET", f"/about/{s['s1']}", who="admin")))
    F.append(("profile settings pending token + bouncing", lambda d: d.req("GET", "/profile/settings", who="s1")))
    # pages.rs: grades observed student pronouns, /register with video/fft/custom handle
    F.append(("grades observed pronouns", lambda d: d.req("GET", "/grades", who="obs")))
    F.append(("register video+fft+handle", lambda d: d.req("GET", "/register")))
    # confirmations.rs: HTML 404/401/unauth, odd id, custom from name
    F.append(("re_send html unauth", lambda d: d.req("POST", f"/confirmations/{s['s1']}/re_send/{s['unconf_cc']}")))
    F.append(("re_send html 401", lambda d: d.req("POST", f"/confirmations/{s['s1']}/re_send/{s['unconf_cc']}", who="s2")))
    F.append(("re_send odd id json", lambda d: d.req("POST", "/confirmations/bogus/re_send", who="admin", accept=J)))
    F.append(("re_send custom from name", lambda d: d.req("POST", f"/confirmations/{s['s1']}/re_send/{s['unconf_cc']}", who="s1", accept=J)))
    # extra_actions.rs: invite_users invalid params
    F.append(("invite_users non-list", lambda d: d.req("POST", f"/courses/{s['c']}/invite_users", who="admin", accept=J, headers=XHR, json_body={"users": "bad"})))
    F.append(("invite_users non-hash", lambda d: d.req("POST", f"/courses/{s['c']}/invite_users", who="admin", accept=J, headers=XHR, json_body={"users": ["bad"]})))
    # create.rs: long unique_id, missing password_confirmation, unavailable locale
    F.append(("create long unique_id", lambda d: d.req("POST", f"/api/v1/accounts/{s['root']}/users", who="admin", accept=J, json_body={"user": {"name": "Long U", "locale": "xx-BAD"}, "pseudonym": {"unique_id": "a" * 101}})))
    F.append(("create unavailable locale ok", lambda d: d.req("POST", f"/api/v1/accounts/{s['root']}/users", who="admin", accept=J, json_body={"user": {"name": "Loc U", "locale": "xx-BAD"}, "pseudonym": {"unique_id": "locu@example.com"}})))
    # planner.rs: online_meeting_url + feedback gravatar + invalid base64 bookmark
    F.append(("planner zoom url + gravatar feedback", lambda d: d.req("GET", "/api/v1/planner/items?start_date=2026-01-01&end_date=2027-12-31", who="s1", accept=J)))
    F.append(("planner invalid bookmark base64", lambda d: d.req("GET", "/api/v1/planner/items?page=bookmark:!!!notbase64!!!", who="s1", accept=J)))
    return F

def efg_w21(s):
    F = []
    # 6 career#show unregistered routes + GET /career/switch_experience
    F.append(("career#show anon", lambda d: d.req("GET", "/career")))
    F.append(("career#show academic", lambda d: d.req("GET", "/career", who="s1")))
    F.append(("career#show path academic", lambda d: d.req("GET", "/career/some/subpath", who="s1")))
    F.append(("career#show switch_experience GET", lambda d: d.req("GET", "/career/switch_experience", who="s1")))
    F.append(("career#show account academic", lambda d: d.req("GET", f"/career/accounts/{s['root']}", who="s1")))
    F.append(("career#show account path academic", lambda d: d.req("GET", f"/career/accounts/{s['root']}/home", who="s1")))
    F.append(("career#show course academic", lambda d: d.req("GET", f"/career/courses/{s['c']}", who="s1")))
    F.append(("career#show course path academic", lambda d: d.req("GET", f"/career/courses/{s['c']}/modules", who="s1")))
    F.append(("career#show course anon 302", lambda d: d.req("GET", f"/career/courses/{s['c']}")))
    # users#update validations, locale, banned domain, non-scalar, non-hash avatar
    F.append(("users#update long name 400", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"name": "x" * 256}})))
    F.append(("users#update blank name ok", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"name": ""}})))
    F.append(("users#update unavail locale", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"locale": "xx-BAD"}})))
    F.append(("users#update non-scalar name", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"name": ["bad"]}})))
    F.append(("users#update banned email 400", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"email": "x@banned.example.com"}})))
    F.append(("users#update non-hash avatar 500", lambda d: d.req("PUT", f"/api/v1/users/{s['s1']}", who="admin", accept=J, json_body={"user": {"avatar": "bad"}})))
    # account_users sort error + search_term too short
    F.append(("account_users sort=role 400", lambda d: d.req("GET", f"/api/v1/accounts/{s['root']}/users?sort=role", who="admin", accept=J)))
    F.append(("account_users search_term short 400", lambda d: d.req("GET", f"/api/v1/accounts/{s['root']}/users?search_term=a", who="admin", accept=J)))
    # dashboard_positions bogus asset 404 & activity_stream bogus context_code
    F.append(("dashboard_positions bogus 404", lambda d: d.req("PUT", "/api/v1/users/self/dashboard_positions", who="s1", accept=J, json_body={"dashboard_positions": {"bogus_1": 1}})))
    F.append(("activity_stream bogus ctx_code", lambda d: d.req("GET", "/api/v1/users/self/activity_stream?context_code=bogus_1", who="s1", accept=J)))
    # observers/observees uuid+lti_id, >255 unique_id, unicode unique_id
    F.append(("observers include uuid+lti_id", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}/observers?include[]=uuid&include[]=lti_id", who="s1", accept=J)))
    F.append(("observees include avatar_url", lambda d: d.req("GET", f"/api/v1/users/{s['obs']}/observees?include[]=avatar_url", who="obs", accept=J)))
    F.append(("observees create >255 unique_id", lambda d: d.req("POST", "/api/v1/users/self/observees", who="obs", accept=J, json_body={"observee": {"unique_id": "a" * 260, "password": "pw"}})))
    F.append(("observees create unicode uid", lambda d: d.req("POST", "/api/v1/users/self/observees", who="obs", accept=J, json_body={"observee": {"unique_id": "Émilie@example.com", "password": "pw"}})))
    # planner items for another user_id (observed vs unauthorized)
    F.append(("planner items other user obs", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}/planner/items", who="obs", accept=J)))
    F.append(("planner items other user 401", lambda d: d.req("GET", f"/api/v1/users/{s['s1']}/planner/items", who="s2", accept=J)))
    return F

SETS = {"prof_upd": prof_upd, "show_w21": show_w21, "unreg_w21": unreg_w21, "c1_w21": c1_w21, "d_w21": d_w21, "efg_w21": efg_w21}
