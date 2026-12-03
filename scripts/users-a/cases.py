"""users-a gate 1 cases: each set has the authorized user, a refused
(Student View) user, and nobody logged in."""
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
    follow: str = None

HTML = "text/html"
XHR = {"X-Requested-With": "XMLHttpRequest"}

def student_view(s):
    out = []
    s1 = s["s1"]
    for who in ["s1", "fake", "unreg", None]:
        out += [
            Case(f"content_shares {who}", "/profile/content_shares", who, accept=HTML),
            Case(f"observees {who}", "/profile/observees", who, accept=HTML),
            Case(f"settings {who}", "/profile/settings", who, accept=HTML),
            Case(f"profile {who}", "/profile", who, accept=HTML),
            Case(f"about s1 {who}", f"/about/{s1}", who, accept=HTML),
            Case(f"api profile self {who}", "/api/v1/users/self/profile", who),
            Case(f"api profile s1 {who}", f"/api/v1/users/{s1}/profile", who),
            Case(f"api profile missing {who}", "/api/v1/users/999999/profile", who),
            Case(f"api avatars self {who}", "/api/v1/users/self/avatars", who),
            Case(f"api avatars missing {who}", "/api/v1/users/999999/avatars", who),
            Case(f"profile_pictures json {who}", "/profile/profile_pictures", who, headers=XHR),
            Case(f"qr_mobile_login json {who}", "/profile/qr_mobile_login", who, headers=XHR),
            Case(f"toggle_disable_inbox {who}", "/profile/toggle_disable_inbox", who, "POST", headers=XHR,
                 form={"user[disable_inbox]": "false"}, rows="SELECT id, preferences FROM users ORDER BY id"),
            Case(f"communication_update {who}", "/profile/communication_update", who, "PUT", headers=XHR,
                 form={"user[send_scores_in_emails]": "true"}, rows="SELECT id, preferences FROM users ORDER BY id"),
            Case(f"create_user_service {who}", "/profile/user_services", who, "POST", headers=XHR,
                 form={"user_service[service]": "diigo"}, rows="SELECT count(*) FROM user_services"),
            Case(f"delete_user_service {who}", "/profile/user_services/1", who, "DELETE", headers=XHR,
                 rows="SELECT count(*) FROM user_services"),
            Case(f"masquerade page {who}", f"/users/{s1}/masquerade", who, accept=HTML),
            Case(f"masquerade json {who}", f"/users/{s1}/masquerade", who),
            Case(f"re_send {who}", f"/confirmations/{s1}/re_send", who, "POST", headers=XHR, write=(who == "s1"),
                 rows="SELECT count(*) FROM messages"),
            Case(f"profile update {who}", "/profile", who, "PUT", headers=XHR, form={"user[short_name]": "Shorty"},
                 write=(who == "s1"), rows="SELECT id, short_name FROM users ORDER BY id"),
        ]
    return out

def remember_me(s):
    out = []
    for key in ["st_s1", "st_s1_rm", "st_fake_rm"]:
        ck = {"Cookie": "@" + key}
        out += [
            Case(f"settings {key}", "/profile/settings", None, accept=HTML, headers=ck, follow="/login"),
            Case(f"profile {key}", "/profile", None, accept=HTML, headers=ck),
            Case(f"about s1 {key}", f"/about/{s['s1']}", None, accept=HTML, headers=ck),
        ]
    return out

def misc(s):
    out = []
    r, t, c, s1 = s["root"], s["teacher"], s["course"], s["s1"]
    links = "SELECT user_id, observer_id, workflow_state FROM user_observers ORDER BY id; SELECT id, workflow_state FROM observer_pairing_codes ORDER BY id"
    out += [
        Case("observe self pairing", "/api/v1/users/self/observees", "s1", "POST", json_body={"pairing_code": s["code"]}, write=True, rows=links),
        Case("observe self credentials", "/api/v1/users/self/observees", "s1", "POST",
             json_body={"observee": {"unique_id": "student.one@example.com", "password": "password123"}}, write=True, rows=links),
        Case("observe self update", f"/api/v1/users/self/observees/{s1}", "s1", "PUT", write=True, rows=links),
        Case("admin observe s1 as s1", f"/api/v1/users/{s1}/observees/{s1}", "admin", "PUT", write=True, rows=links),
    ]
    cc = s["s1_cc"]
    pol = "SELECT communication_channel_id, notification_id, frequency FROM notification_policies ORDER BY id"
    base = f"/api/v1/users/self/communication_channels/{cc}"
    for f in ["bogus", "", " ", "daily"]:
        out += [
            Case(f"pref update {f!r}", f"{base}/notification_preferences/new_announcement", "s1", "PUT",
                 json_body={"notification_preferences": {"frequency": f}}, write=True, rows=pol),
            Case(f"pref category {f!r}", f"{base}/notification_preference_categories/announcement", "s1", "PUT",
                 json_body={"notification_preferences": {"frequency": f}}, write=True, rows=pol),
        ]
    out += [
        Case("pref all second bad", f"{base}/notification_preferences", "s1", "PUT",
             json_body={"notification_preferences": {"new_announcement": {"frequency": "daily"}, "announcement_created_by_you": {"frequency": "bogus"}}}, write=True, rows=pol),
        Case("pref all second missing", f"{base}/notification_preferences", "s1", "PUT",
             json_body={"notification_preferences": {"new_announcement": {"frequency": "weekly"}, "nope_nope": {"frequency": "daily"}}}, write=True, rows=pol),
        Case("pref all ok", f"{base}/notification_preferences", "s1", "PUT",
             json_body={"notification_preferences": {"new_announcement": {"frequency": "weekly"}}}, write=True, rows=pol),
    ]
    for who in ["s1", "teacher", "admin", None]:
        out += [
            Case(f"teacher_activity course {who}", f"/users/{t}/teacher_activity/course/{c}", who, accept=HTML),
            Case(f"teacher_activity student {who}", f"/users/{t}/teacher_activity/student/{s1}", who, accept=HTML),
        ]
    for who in ["s1", "admin", "teacher"]:
        out += [
            Case(f"users#show missing {who}", "/users/999999", who, accept=HTML),
            Case(f"users#show teacher {who}", f"/users/{t}", who, accept=HTML),
            Case(f"users#show in account missing {who}", f"/accounts/{r}/users/999999", who, accept=HTML),
            Case(f"users#show in account s1 {who}", f"/accounts/{r}/users/{s1}", who, accept=HTML),
        ]
    for et in ["", "bogus", "student", "student_view", "TA", "teacher"]:
        out.append(Case(f"acct users enrollment_type {et!r}", f"/api/v1/accounts/{r}/users?enrollment_type={et}", "admin"))
    out.append(Case("acct users bogus type with search", f"/api/v1/accounts/{r}/users?enrollment_type=bogus&search_term=stu", "admin"))
    th = "SELECT observer_id, user_id, alert_type, threshold, workflow_state FROM observer_alert_thresholds ORDER BY id"
    for body in [{}, {"observer_alert_threshold": ""}, {"observer_alert_threshold": {}}, {"observer_alert_threshold": False}]:
        out.append(Case(f"threshold create {body}", "/api/v1/users/self/observer_alert_thresholds", "s1", "POST", json_body=body, write=True, rows=th))
    er = "SELECT message, category, request_method, user_id, account_id FROM error_reports ORDER BY id"
    for q in ["", "&search_term=deleted", "&search_term=12", "&search_term=a_b%25", "&search_term=O'Neil"]:
        for who in ["admin", "s1"]:
            out.append(Case(f"acct users deleted {q} {who}", f"/api/v1/accounts/{r}/users?include_deleted_users=true{q}", who, write=True, rows=er))
    return out

SETS = {"misc": misc, "student_view": student_view, "remember_me": remember_me}
