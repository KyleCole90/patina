"""Draft Gate 1 cases for Batch 2 routes (folders web CRUD, files web/thumbnails/images/inline_view,
discussion_entries web CRUD + discussion_topics#destroy, users/profile remaining, courses remaining).
Every set includes authorized, refused, and logged-out requests."""

from cases import Case, JSON_XHR

def folders_web(s):
    out = []
    c, g, r, s1 = s["course"], s["group"], s["root"], s["s1_id"]
    cf, gf, af, uf = s["c_root"], s["g_root"], s["a_root"], s["u_root"]
    for who in ["admin", "teacher", "s1", "outsider", None]:
        out += [
            Case(f"course folders index {who}", f"/courses/{c}/folders", who, headers=JSON_XHR),
            Case(f"group folders index {who}", f"/groups/{g}/folders", who, headers=JSON_XHR),
            Case(f"user folders index {who}", f"/users/{s1}/folders", who, headers=JSON_XHR),
            Case(f"account folders index {who}", f"/accounts/{r}/folders", who, headers=JSON_XHR),
            Case(f"course folder show html {who}", f"/courses/{c}/folders/{cf}", who, accept="text/html"),
            Case(f"group folder show html {who}", f"/groups/{g}/folders/{gf}", who, accept="text/html"),
            Case(f"user folder show html {who}", f"/users/{s1}/folders/{uf}", who, accept="text/html"),
            Case(f"account folder show html {who}", f"/accounts/{r}/folders/{af}", who, accept="text/html"),
        ]
    sql_f = lambda s: "SELECT id, name, workflow_state FROM folders ORDER BY id"
    for who in ["teacher", "s1", None]:
        out += [
            Case(f"course folder create json {who}", f"/courses/{c}/folders", who, "POST", headers=JSON_XHR, json_body={"folder": {"name": "NewDir", "parent_folder_id": cf}}, write=True, rows=sql_f),
            Case(f"course folder update json {who}", f"/courses/{c}/folders/{s['c_sub_folder']}", who, "PUT", headers=JSON_XHR, json_body={"folder": {"name": "RenamedDir"}}, write=True, rows=sql_f),
            Case(f"course folder patch json {who}", f"/courses/{c}/folders/{s['c_sub_folder']}", who, "PATCH", headers=JSON_XHR, json_body={"folder": {"name": "PatchedDir"}}, write=True, rows=sql_f),
            Case(f"course folder destroy json {who}", f"/courses/{c}/folders/{s['c_sub_folder']}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_f),
        ]
    return out

def files_web_b2(s):
    out = []
    c, g, r, s1 = s["course"], s["group"], s["root"], s["s1_id"]
    cf, cl, gf, af, uf = s["c_file"], s["c_locked"], s["g_file"], s["a_file"], s["u_file"]
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"thumb normal {who}", f"/images/thumbnails/{cf}", who, accept="text/html"),
            Case(f"thumb locked {who}", f"/images/thumbnails/{cl}", who, accept="text/html"),
            Case(f"thumb bad uuid {who}", f"/images/thumbnails/{cf}/wronguuid", who, accept="text/html"),
            Case(f"course inline_view {who}", f"/courses/{c}/files/{cf}/inline_view", who, "POST", headers=JSON_XHR),
            Case(f"course inline_view locked {who}", f"/courses/{c}/files/{cl}/inline_view", who, "POST", headers=JSON_XHR),
            Case(f"user inline_view {who}", f"/users/{s1}/files/{uf}/inline_view", who, "POST", headers=JSON_XHR),
            Case(f"course preview {who}", f"/courses/{c}/files/{cf}/preview", who, accept="text/html"),
            Case(f"group preview {who}", f"/groups/{g}/files/{gf}/preview", who, accept="text/html"),
            Case(f"user preview {who}", f"/users/{s1}/files/{uf}/preview", who, accept="text/html"),
            Case(f"account preview {who}", f"/accounts/{r}/files/{af}/preview", who, accept="text/html"),
            Case(f"course images {who}", f"/courses/{c}/images", who, accept="text/html", headers=JSON_XHR),
        ]
    sql_a = lambda s: "SELECT id, display_name, file_state, locked FROM attachments ORDER BY id"
    for who in ["teacher", "s1", None]:
        out += [
            Case(f"course file update {who}", f"/courses/{c}/files/{cf}", who, "PUT", headers=JSON_XHR, json_body={"attachment": {"display_name": "renamed.txt"}}, write=True, rows=sql_a),
            Case(f"course file destroy {who}", f"/courses/{c}/files/{cf}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_a),
        ]
    return out

def discussions_web_b2(s):
    out = []
    c, g, e, ge = s["course"], s["group"], s["entry"], s["grp_entry"]
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"course entry show html {who}", f"/courses/{c}/discussion_entries/{e}", who, accept="text/html"),
            Case(f"course entry show json {who}", f"/courses/{c}/discussion_entries/{e}", who, headers=JSON_XHR),
            Case(f"group entry show json {who}", f"/groups/{g}/discussion_entries/{ge}", who, headers=JSON_XHR),
        ]
    sql_e = lambda s: "SELECT id, workflow_state, message FROM discussion_entries ORDER BY id"
    sql_t = lambda s: "SELECT id, workflow_state FROM discussion_topics ORDER BY id"
    for who in ["teacher", "s2", None]:
        out += [
            Case(f"course entry destroy {who}", f"/courses/{c}/discussion_entries/{e}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_e),
            Case(f"course topic destroy {who}", f"/courses/{c}/discussion_topics/{s['topic']}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_t),
        ]
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"group entry destroy {who}", f"/groups/{g}/discussion_entries/{ge}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_e),
            Case(f"group topic destroy {who}", f"/groups/{g}/discussion_topics/{s['grp_topic']}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_t),
        ]
    return out

def users_b2(s):
    out = []
    s1 = s["s1_id"]
    for who in ["admin", "teacher", "s1", "outsider", None]:
        out += [
            Case(f"graded_submissions {who}", f"/api/v1/users/{s1}/graded_submissions", who),
            Case(f"admin_split {who}", f"/users/{s1}/admin_split", who, accept="text/html"),
            Case(f"create_user_service bad {who}", "/profile/user_services", who, "POST", headers=JSON_XHR, json_body={"user_service": {"service": "invalid", "user_name": "a", "password": "b"}}),
        ]
    sql_prefs = lambda s: f"SELECT id, preferences FROM users WHERE id = {s['s1_id']}"
    sql_us = lambda s: "SELECT id, service, workflow_state FROM user_services ORDER BY id"
    sql_u = lambda s: f"SELECT id, name, short_name FROM users WHERE id = {s['s1_id']}"
    for who in ["s1", None]:
        out += [
            Case(f"comm_update prefs {who}", "/profile/communication_update", who, "PUT", headers=JSON_XHR, json_body={"user": {"no_submission_comments_inbox": "true"}}, write=True, rows=sql_prefs),
            Case(f"close_notification {who}", f"/dashboard/account_notifications/{s['acct_notif']}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_prefs),
            Case(f"delete_user_service {who}", f"/profile/user_services/{s['user_service']}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_us),
        ]
    for who in ["admin", "outsider", None]:
        out.append(Case(f"acct user update {who}", f"/accounts/{s['root']}/users/{s1}", who, "PUT", headers=JSON_XHR, json_body={"user": {"short_name": "StuRenamed"}}, write=True, rows=sql_u))
    return out

def courses_b2(s):
    out = []
    c, s1 = s["course"], s["s1_id"]
    for who in ["admin", "teacher", "s1", "outsider", None]:
        out += [
            Case(f"sis_publish_status {who}", f"/courses/{c}/details/sis_publish", who, headers=JSON_XHR),
            Case(f"youtube_migration page {who}", f"/courses/{c}/youtube_migration", who, accept="text/html"),
            Case(f"youtube_migration scan {who}", f"/api/v1/courses/{c}/youtube_migration/scan", who),
            Case(f"youtube_migration conv_status {who}", f"/api/v1/courses/{c}/youtube_migration/conversion_status", who),
            Case(f"offline_web_exports {who}", f"/courses/{c}/offline_web_exports", who, accept="text/html"),
            Case(f"observer_pairing_codes {who}", f"/courses/{c}/observer_pairing_codes.csv", who, accept="text/csv", write=True),
        ]
    sql_lim = lambda s: "SELECT user_id, limit_privileges_to_course_section FROM enrollments ORDER BY id"
    sql_enr = lambda s: "SELECT id, course_section_id FROM enrollments ORDER BY id"
    sql_crs = lambda s: "SELECT id, workflow_state FROM courses ORDER BY id"
    for who in ["teacher", "s1", None]:
        out += [
            Case(f"limit_user {who}", f"/courses/{c}/limit_user_grading/{s1}", who, "POST", headers=JSON_XHR, form={"limit": "1"}, write=True, rows=sql_lim),
            Case(f"link_enrollment {who}", f"/courses/{c}/link_enrollment", who, "POST", headers=JSON_XHR, form={"enrollment_id": str(s["e_obs"]), "student_id": str(s1)}, write=True, rows=lambda s: "SELECT id, associated_user_id FROM enrollments ORDER BY id"),
            Case(f"move_enrollment {who}", f"/courses/{c}/move_enrollment/{s['e_s1']}", who, "POST", headers=JSON_XHR, form={"course_section_id": str(s["sec2"])}, write=True, rows=sql_enr),
        ]
    for who in ["admin", "s1", None]:
        out.append(Case(f"unconclude {who}", f"/courses/{s['concluded_course']}/unconclude", who, "POST", write=True, rows=sql_crs))
    return out

def pseudonyms_b2(s):
    out = []
    s1, p2 = s["s1_id"], s["s1_p2"]
    for who in ["s1", None]:
        out.append(Case(f"forgot_password get json {who}", "/forgot_password", who, "GET", headers=JSON_XHR))
    sql_p = lambda s: "SELECT id, unique_id, workflow_state FROM pseudonyms ORDER BY id"
    for who in ["admin", "s1", "outsider", None]:
        out += [
            Case(f"profile pseudonym create {who}", "/profile/pseudonyms", who, "POST", headers=JSON_XHR, json_body={"pseudonym": {"unique_id": "newlogin@example.com", "password": "Password123!", "password_confirmation": "Password123!"}}, write=True, rows=sql_p),
            Case(f"user pseudonym update {who}", f"/users/{s1}/pseudonyms/{p2}", who, "PUT", headers=JSON_XHR, json_body={"pseudonym": {"unique_id": "renamed@example.com"}}, write=True, rows=sql_p),
            Case(f"user pseudonym destroy {who}", f"/users/{s1}/pseudonyms/{p2}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_p),
            Case(f"profile pseudonym destroy {who}", f"/profile/pseudonyms/{p2}", who, "DELETE", headers=JSON_XHR, write=True, rows=sql_p),
        ]
    return out
