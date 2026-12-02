"""Gate 1 case sets for routes-files-users-courses.
Every set includes authorized, refused, and logged-out requests."""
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

JSON_XHR = {"X-Requested-With": "XMLHttpRequest"}

def discussions(s):
    out = []
    c, g, ag = s["course"], s["group"], s["acct_group"]
    t, t2, ta, gt, agt = s["topic"], s["topic2"], s["topic_ann"], s["grp_topic"], s["acct_grp_topic"]
    sm, gsm, ie = s["summary"], s["grp_summary"], s["insight_entry"]

    # Group summaries & insights reads
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"grp find_summary {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/summaries", who),
            Case(f"grp insight {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/insights", who),
            Case(f"grp insight_entries {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/insights/entries", who),
            Case(f"acct_grp insight {who}", f"/api/v1/groups/{ag}/discussion_topics/{agt}/insights", who),
            Case(f"course topic extras {who}", f"/courses/{c}/discussion_topics/{t}/entries", who, accept="text/html"),
            Case(f"grp topic extras {who}", f"/groups/{g}/discussion_topics/{gt}/entries", who, accept="text/html"),
            Case(f"grp insights page {who}", f"/groups/{g}/discussion_topics/{gt}/insights", who, accept="text/html"),
        ]

    # Writes: disable_summary
    sql_sum_en = lambda s: f"SELECT id, summary_enabled FROM discussion_topics WHERE id IN ({s['topic']}, {s['grp_topic']}) ORDER BY id"
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"course disable_summary {who}", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/disable", who, "PUT", write=(who == "teacher"), rows=sql_sum_en),
            Case(f"grp disable_summary {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/summaries/disable", who, "PUT", write=(who == "teacher"), rows=sql_sum_en),
        ]

    # Writes: summary_feedback
    sql_fb = lambda s: "SELECT discussion_topic_summary_id, user_id, liked, disliked, summary_disabled, comment FROM discussion_topic_summary_feedback ORDER BY id"
    for act in ["seen", "like", "dislike", "reset_like", "disable_summary", "bogus"]:
        out.append(Case(f"course summary_feedback {act}", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{sm}/feedback", "teacher", "POST", json_body={"_action": act}, write=(act != "bogus"), rows=sql_fb))
    out += [
        Case("course summary_feedback comment blank", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{sm}/feedback", "teacher", "POST", json_body={"_action": "add_comment", "comment": ""}, write=False, rows=sql_fb),
        Case("course summary_feedback comment not disliked", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{sm}/feedback", "teacher", "POST", json_body={"_action": "add_comment", "comment": "bad"}, write=False, rows=sql_fb),
        Case("course summary_feedback missing", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/999999/feedback", "teacher", "POST", json_body={"_action": "like"}),
        Case("course summary_feedback student refused", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{sm}/feedback", "s1", "POST", json_body={"_action": "like"}, rows=sql_fb),
        Case("course summary_feedback anon", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{sm}/feedback", None, "POST", json_body={"_action": "like"}, rows=sql_fb),
        Case("grp summary_feedback teacher", f"/api/v1/groups/{g}/discussion_topics/{gt}/summaries/{gsm}/feedback", "teacher", "POST", json_body={"_action": "like"}, write=True, rows=sql_fb),
    ]

    # Writes: insight_generation & insight_entry_update & group find_or_create_summary
    sql_ins = lambda s: "SELECT discussion_topic_id, user_id, workflow_state FROM discussion_topic_insights ORDER BY id; SELECT tag, priority, strand, singleton FROM delayed_jobs ORDER BY id"
    sql_ie = lambda s: "SELECT id, ai_evaluation_human_reviewer_id, ai_evaluation_human_feedback_liked, ai_evaluation_human_feedback_disliked, ai_evaluation_human_feedback_notes FROM discussion_topic_insight_entries ORDER BY id"
    for who in ["teacher", "s1", None]:
        out += [
            Case(f"course insight_gen {who}", f"/api/v1/courses/{c}/discussion_topics/{t}/insights", who, "POST", write=(who == "teacher"), rows=sql_ins),
            Case(f"grp insight_gen {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/insights", who, "POST", write=(who == "teacher"), rows=sql_ins),
            Case(f"grp find_or_create_summary {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/summaries", who, "POST"),
            Case(f"course insight_entry_update {who}", f"/api/v1/courses/{c}/discussion_topics/{t}/insights/entries/{ie}", who, "PUT", json_body={"relevance_human_feedback_action": "like", "relevance_human_feedback_notes": "nice"}, write=(who == "teacher"), rows=sql_ie),
            Case(f"grp insight_entry_update {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/insights/entries/999999", who, "PUT", json_body={"relevance_human_feedback_action": "like", "relevance_human_feedback_notes": ""}),
        ]
    out += [
        Case("course insight_entry_update bad action", f"/api/v1/courses/{c}/discussion_topics/{t}/insights/entries/{ie}", "teacher", "PUT", json_body={"relevance_human_feedback_action": "nope", "relevance_human_feedback_notes": ""}),
        Case("course insight_entry_update missing notes", f"/api/v1/courses/{c}/discussion_topics/{t}/insights/entries/{ie}", "teacher", "PUT", json_body={"relevance_human_feedback_action": "like"}),
        Case("course insight_entry_update missing entry", f"/api/v1/courses/{c}/discussion_topics/{t}/insights/entries/999999", "teacher", "PUT", json_body={"relevance_human_feedback_action": "like", "relevance_human_feedback_notes": ""}),
    ]

    # Writes: accessibility scan & queue_scan
    sql_a11y = lambda s: "SELECT course_id, discussion_topic_id, announcement_id, workflow_state, issue_count FROM accessibility_resource_scans ORDER BY id; SELECT discussion_topic_id, announcement_id, rule_type, workflow_state FROM accessibility_issues ORDER BY id; SELECT tag, priority, singleton FROM delayed_jobs ORDER BY id"
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"course a11y scan {who}", f"/api/v1/courses/{c}/discussion_topics/{t}/accessibility/scan", who, "POST", write=(who == "teacher"), rows=sql_a11y),
            Case(f"course a11y queue_scan {who}", f"/api/v1/courses/{c}/discussion_topics/{t}/accessibility/queue_scan", who, "POST", write=(who == "teacher"), rows=sql_a11y),
            Case(f"grp a11y scan {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/accessibility/scan", who, "POST"),
            Case(f"grp a11y queue_scan {who}", f"/api/v1/groups/{g}/discussion_topics/{gt}/accessibility/queue_scan", who, "POST"),
        ]

    # Writes: migrate_disallow & update_discussion_types
    sql_types = lambda s: f"SELECT id, discussion_type FROM discussion_topics WHERE id IN ({s['topic']}, {s['topic2']}) ORDER BY id"
    for who in ["teacher", "s1", None]:
        out += [
            Case(f"migrate_disallow {who}", f"/api/v1/courses/{c}/discussion_topics/migrate_disallow", who, "PUT", write=(who == "teacher"), rows=sql_types),
            Case(f"update_discussion_types {who}", f"/api/v1/courses/{c}/discussion_topics/update_discussion_types", who, "PUT", json_body={"threaded": [t], "not_threaded": [t2]}, write=(who == "teacher"), rows=sql_types),
        ]
    out += [
        Case("update_discussion_types empty", f"/api/v1/courses/{c}/discussion_topics/update_discussion_types", "teacher", "PUT", json_body={"threaded": [], "not_threaded": []}),
        Case("update_discussion_types incomplete", f"/api/v1/courses/{c}/discussion_topics/update_discussion_types", "teacher", "PUT", json_body={"threaded": [t], "not_threaded": []}),
    ]
    return out

def users(s):
    out = []
    c, g, r = s["course"], s["group"], s["root"]
    s1, s2 = s["s1_id"], s["s2_id"]

    # expire_mobile_sessions with :id
    sql_tok = lambda s: "SELECT id, user_id, workflow_state FROM access_tokens ORDER BY id"
    for who in ["admin", "teacher", "s1", None]:
        out.append(Case(f"expire_mobile_sessions {who}", f"/api/v1/users/{s1}/mobile_sessions", who, "DELETE", write=(who == "admin"), rows=sql_tok))
    out.append(Case("expire_mobile_sessions missing", "/api/v1/users/999999/mobile_sessions", "admin", "DELETE"))

    # Profile pages & JSON
    for who in ["teacher", "s1", "unreg", None]:
        out += [
            Case(f"profile/observees {who}", "/profile/observees", who, accept="text/html"),
            Case(f"profile/qr_mobile_login {who}", "/profile/qr_mobile_login", who, accept="text/html"),
            Case(f"profile/profile_pictures {who}", "/profile/profile_pictures", who, accept="application/json", headers=JSON_XHR),
            Case(f"search/bookmarks {who}", "/search/bookmarks?service_type=delicious", who, accept="application/json", headers=JSON_XHR),
        ]
    out.append(Case("profile/profile_pictures non-xhr", "/profile/profile_pictures", "s1", accept="application/json"))

    # Profile & user pref writes
    sql_prefs = lambda s: f"SELECT id, preferences FROM users WHERE id = {s['s1_id']}"
    for who in ["s1", "unreg", None]:
        out += [
            Case(f"toggle_disable_inbox false {who}", "/profile/toggle_disable_inbox", who, "POST", headers=JSON_XHR, json_body={"user": {"disable_inbox": False}}, write=(who == "s1"), rows=sql_prefs),
            Case(f"toggle_hide_dashcard {who}", "/users/toggle_hide_dashcard_color_overlays", who, "POST", headers=JSON_XHR, write=(who in ("s1", "unreg")), rows=sql_prefs),
            Case(f"PATCH /profile {who}", "/profile", who, "PATCH", headers=JSON_XHR, form={"user[short_name]": "Patched Name"}, write=(who == "s1"), rows=lambda s: f"SELECT id, short_name FROM users WHERE id = {s['s1_id']}"),
        ]

    # /users/:user_id/grades & PUT /users/:id
    for who in ["s1", "outsider", None]:
        out += [
            Case(f"users/grades {who}", f"/users/{s1}/grades", who, accept="text/html"),
            Case(f"PUT /users/:id {who}", f"/users/{s1}", who, "PUT", headers=JSON_XHR, form={"user[short_name]": "Put Name"}, write=(who == "s1"), rows=lambda s: f"SELECT id, short_name FROM users WHERE id = {s['s1_id']}"),
        ]

    # media_download in courses, groups, accounts
    for who in ["s1", None]:
        out += [
            Case(f"course media_download {who}", f"/courses/{c}/media_download?entryId=1", who, accept="text/html"),
            Case(f"group media_download {who}", f"/groups/{g}/media_download?entryId=1", who, accept="text/html"),
            Case(f"account media_download {who}", f"/accounts/{r}/media_download?entryId=1", who, accept="text/html"),
        ]

    # users/new
    for who in ["admin", "s1", None]:
        out += [
            Case(f"users/new html {who}", "/users/new", who, accept="text/html"),
            Case(f"users/new json {who}", "/users/new", who, accept="application/json"),
            Case(f"acct users/new json {who}", f"/accounts/{r}/users/new", who, accept="application/json"),
        ]
    return out

def files(s):
    out = []
    c, g, r, s1 = s["course"], s["group"], s["root"], s["s1_id"]
    cf, csf, cl, ch = s["c_file"], s["c_sub_file"], s["c_locked"], s["c_hidden"]
    gf, gl, af, uf = s["g_file"], s["g_locked"], s["a_file"], s["u_file"]

    # Group files API show + security (locked file)
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out += [
            Case(f"api group file show {who}", f"/api/v1/groups/{g}/files/{gf}", who),
            Case(f"api group locked file {who}", f"/api/v1/groups/{g}/files/{gl}", who),
        ]

    # CORS OPTIONS
    out += [
        Case("cors create_success with origin", f"/api/v1/files/{cf}/create_success", None, "OPTIONS", headers={"Origin": "http://www.example.com"}),
        Case("cors create_success no origin", f"/api/v1/files/{cf}/create_success", None, "OPTIONS"),
    ]

    # update_word_count
    sql_wc = lambda s: f"SELECT id, word_count FROM attachments WHERE id = {s['c_file']}"
    out += [
        Case("update_word_count valid", "/api/v1/files/update_word_count", None, "POST", json_body={"attachment_jwt": s["att_jwt"], "word_count": 42}, write=True, rows=sql_wc),
        Case("update_word_count missing jwt", "/api/v1/files/update_word_count", None, "POST", json_body={"word_count": 42}),
        Case("update_word_count missing wc", "/api/v1/files/update_word_count", None, "POST", json_body={"attachment_jwt": s["att_jwt"]}),
        Case("update_word_count bad jwt", "/api/v1/files/update_word_count", None, "POST", json_body={"attachment_jwt": "bad.jwt.tok", "word_count": 42}),
        Case("update_word_count bad wc", "/api/v1/files/update_word_count", None, "POST", json_body={"attachment_jwt": s["att_jwt"], "word_count": "abc"}),
    ]

    # /files/:id/public_url (non-API) + security checks
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"web public_url normal {who}", f"/files/{cf}/public_url", who, headers=JSON_XHR),
            Case(f"web public_url locked {who}", f"/files/{cl}/public_url", who, headers=JSON_XHR),
            Case(f"web public_url hidden {who}", f"/files/{ch}/public_url", who, headers=JSON_XHR),
            Case(f"web public_url private user {who}", f"/files/{uf}/public_url", who, headers=JSON_XHR),
        ]
    out.append(Case("web public_url non-xhr", f"/files/{cf}/public_url", "teacher"))

    # Non-API quota
    for who in ["admin", "teacher", "s1", "outsider", None]:
        out += [
            Case(f"course quota {who}", f"/courses/{c}/files/quota", who, headers=JSON_XHR),
            Case(f"group quota {who}", f"/groups/{g}/files/quota", who, headers=JSON_XHR),
            Case(f"user quota {who}", f"/users/{s1}/files/quota", who, headers=JSON_XHR),
            Case(f"account quota {who}", f"/accounts/{r}/files/quota", who, headers=JSON_XHR),
        ]

    # /users/:user_id/files* (s2 has 1 enrollment and no groups -> served by Rust; s1 has groups -> fallback)
    for who in ["s2", "s1", "outsider", None]:
        uid = s["s2_id"] if who == "s2" else s["s1_id"]
        out += [
            Case(f"user files index {who}", f"/users/{uid}/files", who, accept="text/html"),
            Case(f"user files folder {who}", f"/users/{uid}/files/folder", who, accept="text/html"),
            Case(f"user files folder sub {who}", f"/users/{uid}/files/folder/sub", who, accept="text/html"),
            Case(f"user files search {who}", f"/users/{uid}/files/search", who, accept="text/html"),
        ]

    # Downloads & show_relative / file_contents (including locked/hidden security checks!)
    for who in ["admin", "teacher", "s1", "s2", "outsider", None]:
        out += [
            Case(f"course file_contents root {who}", f"/courses/{c}/file_contents/course%20files/hello.txt", who, accept="text/html"),
            Case(f"course file_contents nested {who}", f"/courses/{c}/file_contents/course%20files/sub/nested.txt", who, accept="text/html"),
            Case(f"course file_contents locked {who}", f"/courses/{c}/file_contents/course%20files/locked.txt", who, accept="text/html"),
            Case(f"course file_contents hidden {who}", f"/courses/{c}/file_contents/course%20files/hidden.txt", who, accept="text/html"),
            Case(f"group download {who}", f"/groups/{g}/files/{gf}/download", who, accept="text/html"),
            Case(f"group download locked {who}", f"/groups/{g}/files/{gl}/download", who, accept="text/html"),
            Case(f"group file_contents {who}", f"/groups/{g}/file_contents/files/grp.txt", who, accept="text/html"),
            Case(f"group show_relative {who}", f"/groups/{g}/files/{gf}/files/grp.txt", who, accept="text/html"),
            Case(f"account download {who}", f"/accounts/{r}/files/{af}/download", who, accept="text/html"),
            Case(f"account file_contents {who}", f"/accounts/{r}/file_contents/files/acct.txt", who, accept="text/html"),
            Case(f"account show_relative {who}", f"/accounts/{r}/files/{af}/files/acct.txt", who, accept="text/html"),
        ]
    return out

def courses(s):
    out = []
    c = s["course"]

    # dismiss_migration_limitation_message
    sql_qma = lambda s: "SELECT id, course_id, user_id FROM quiz_migration_alerts ORDER BY id"
    for who in ["teacher", "s1", None]:
        out.append(Case(f"dismiss_qma {who}", f"/api/v1/courses/{c}/dismiss_migration_limitation_message", who, "POST", write=(who == "teacher"), rows=sql_qma))

    # self_enrollment (short code, long code, bad code)
    for who in ["s1", "outsider", None]:
        out += [
            Case(f"self_enrollment short {who}", f"/courses/{c}/self_enrollment/SELF42", who, accept="text/html"),
            Case(f"self_enrollment long {who}", f"/courses/{c}/self_enrollment/{s['course_long_code']}", who, accept="text/html"),
            Case(f"self_enrollment bad {who}", f"/courses/{c}/self_enrollment/WRONG", who, accept="text/html"),
        ]

    # self_unenrollment
    sql_enr = lambda s: "SELECT user_id, workflow_state, self_enrolled FROM enrollments ORDER BY id; SELECT enrollment_id, state FROM enrollment_states ORDER BY enrollment_id"
    out += [
        Case("self_unenrollment s1 valid", f"/courses/{c}/self_unenrollment/{s['e_s1_uuid']}", "s1", "POST", headers=JSON_XHR, write=True, rows=sql_enr),
        Case("self_unenrollment s1 wrong uuid", f"/courses/{c}/self_unenrollment/wrong", "s1", "POST", headers=JSON_XHR, rows=sql_enr),
        Case("self_unenrollment s2 not self_enrolled", f"/courses/{c}/self_unenrollment/{s['e_s2_uuid']}", "s2", "POST", headers=JSON_XHR, rows=sql_enr),
        Case("self_unenrollment outsider", f"/courses/{c}/self_unenrollment/{s['e_s1_uuid']}", "outsider", "POST", headers=JSON_XHR, rows=sql_enr),
        Case("self_unenrollment anon", f"/courses/{c}/self_unenrollment/{s['e_s1_uuid']}", None, "POST", headers=JSON_XHR, rows=sql_enr),
    ]

    # re_send_invitations
    sql_dj = lambda s: "SELECT tag, singleton FROM delayed_jobs ORDER BY id"
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"re_send_invitations json {who}", f"/courses/{c}/re_send_invitations", who, "POST", accept="application/json", headers=JSON_XHR, write=(who == "teacher"), rows=sql_dj),
            Case(f"re_send_invitations html {who}", f"/courses/{c}/re_send_invitations", who, "POST", accept="text/html", write=(who == "teacher"), rows=sql_dj),
        ]

    # GET student_view
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"GET student_view {who}", f"/courses/{c}/student_view", who, "GET", accept="text/html"),
            Case(f"GET student_view redir {who}", f"/courses/{c}/student_view/1", who, "GET", accept="text/html"),
        ]
    return out

SETS = {
    "discussions": discussions,
    "users": users,
    "files": files,
    "courses": courses,
}

import cases_b2 as _b2
SETS.update({
    "folders_web": _b2.folders_web,
    "files_web_b2": _b2.files_web_b2,
    "discussions_web_b2": _b2.discussions_web_b2,
    "users_b2": _b2.users_b2,
    "courses_b2": _b2.courses_b2,
    "pseudonyms_b2": _b2.pseudonyms_b2,
})
try:
    import cases_b3 as _b3
    SETS["public_feeds_b3"] = _b3.public_feeds_b3
except ImportError:
    pass
