"""Gate 1 case sets for fuc-tail. Every set has authorized, refused and
logged-out requests. The previous worker's sets are importable too."""
import os, sys
_PREV = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "routes-files-users-courses")
sys.path.insert(1, _PREV)
import importlib.util
_spec = importlib.util.spec_from_file_location("rfuc_cases", os.path.join(_PREV, "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
sys.modules["cases"] = _prev  # its cases_b2 imports `cases`
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)

USER_ROWS = lambda s: (
    "SELECT id, workflow_state, deleted_at, updated_at FROM users ORDER BY id; "
    "SELECT id, workflow_state, deleted_at, updated_at FROM pseudonyms ORDER BY id; "
    "SELECT id, workflow_state FROM communication_channels ORDER BY id; "
    "SELECT user_id, account_id, depth FROM user_account_associations ORDER BY user_id, account_id; "
    "SELECT id, workflow_state FROM account_users ORDER BY id; "
    "SELECT account_user_id, action, performing_user_id FROM auditor_account_user_records ORDER BY id; "
    "SELECT pseudonym_id, action, performing_user_id FROM auditor_pseudonym_records ORDER BY id"
)

def users_tail(s):
    out = []
    for who in ["sa", "admin", "teacher", None]:
        w = who == "sa"
        out += [
            Case(f"clear_cache lonely {who}", f"/api/v1/users/{s['lonely_id']}/clear_cache", who, "POST", write=w, rows=USER_ROWS),
            Case(f"clear_cache s1 {who}", f"/api/v1/users/{s['s1_id']}/clear_cache", who, "POST", write=w, rows=USER_ROWS),
            Case(f"destroy lonely {who}", f"/api/v1/users/{s['lonely_id']}", who, "DELETE", write=w, rows=USER_ROWS),
            Case(f"destroy lonely_admin {who}", f"/api/v1/users/{s['lonely_admin_id']}", who, "DELETE", write=w, rows=USER_ROWS),
        ]
    out += [
        Case("clear_cache self sa", "/api/v1/users/self/clear_cache", "sa", "POST", write=True, rows=USER_ROWS),
        Case("clear_cache missing sa", "/api/v1/users/999999/clear_cache", "sa", "POST"),
        Case("destroy missing sa", "/api/v1/users/999999", "sa", "DELETE"),
        Case("destroy missing teacher", "/api/v1/users/999999", "teacher", "DELETE"),
        Case("oauth google_drive s1", "/oauth?service=google_drive", "s1", accept="text/html"),
        Case("oauth google_drive anon", "/oauth?service=google_drive", None, accept="text/html"),
        Case("oauth google_drive return_to s1", "/oauth?service=google_drive&return_to=/courses", "s1", accept="text/html"),
        Case("oauth diigo s1", "/oauth?service=diigo", "s1", accept="text/html"),
        Case("destroy s1 (enrolled) sa", f"/api/v1/users/{s['s1_id']}", "sa", "DELETE", write=True, rows=USER_ROWS),
    ]
    return out

YT_ROWS = lambda s: (
    "SELECT id, tag, context_type, context_id, workflow_state, delayed_job_id IS NOT NULL FROM progresses ORDER BY id; "
    "SELECT tag, priority, strand, max_attempts, queue, handler FROM delayed_jobs ORDER BY id"
)

def courses_tail(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out.append(Case(f"yt scan POST {who}", f"/api/v1/courses/{c}/youtube_migration/scan", who, "POST", write=(who == "teacher"), rows=YT_ROWS))
    out.append(Case("yt scan POST missing course", "/api/v1/courses/999999/youtube_migration/scan", "teacher", "POST"))
    return out

SETS.update({"users_tail": users_tail, "courses_tail": courses_tail})

ENTRY_ROWS = lambda s: (
    "SELECT id, message, workflow_state, editor_id, edited_at, updated_at, attachment_id FROM discussion_entries ORDER BY id; "
    "SELECT discussion_entry_id, user_id, message FROM discussion_entry_versions ORDER BY id; "
    "SELECT tag, strand, singleton FROM delayed_jobs ORDER BY id"
)

def entries_tail(s):
    c, g, e, ge = s["course"], s["group"], s["entry"], s["grp_entry"]
    out = []
    for who in ["s1", "teacher", "s2", "outsider", None]:
        w = who in ("s1", "teacher")
        out += [
            Case(f"course entry PUT json {who}", f"/courses/{c}/discussion_entries/{e}", who, "PUT",
                 form={"discussion_entry[message]": "<p>Edited by web</p>"}, write=w, rows=ENTRY_ROWS),
            Case(f"course entry PATCH html {who}", f"/courses/{c}/discussion_entries/{e}", who, "PATCH", accept="text/html",
                 form={"discussion_entry[message]": "<p>Edited html</p>"}, write=w, rows=ENTRY_ROWS),
            Case(f"group entry PUT json {who}", f"/groups/{g}/discussion_entries/{ge}", who, "PUT",
                 form={"message": "<p>Group edit</p>"}, write=w, rows=ENTRY_ROWS),
        ]
    out += [
        Case("course entry PUT missing", f"/courses/{c}/discussion_entries/999999", "s1", "PUT", form={"message": "x"}),
        Case("course entry PUT group entry", f"/courses/{c}/discussion_entries/{ge}", "s1", "PUT", form={"message": "x"}),
        Case("course entry PUT no message", f"/courses/{c}/discussion_entries/{e}", "s1", "PUT", form={"discussion_entry[foo]": "x"}, write=True, rows=ENTRY_ROWS),
    ]
    return out

SETS["entries_tail"] = entries_tail

def files_tail(s):
    out = []
    for who in ["s1", "teacher", "outsider", None]:
        out += [
            Case(f"bare file show own {who}", f"/files/{s['u_file']}", who, accept="text/html"),
            Case(f"bare file show course file {who}", f"/files/{s['c_file']}", who, accept="text/html"),
            Case(f"bare file download {who}", f"/files/{s['u_file']}?download=1", who, accept="text/html"),
            Case(f"bare file preview course {who}", f"/files/{s['c_file']}?preview=1", who, accept="text/html"),
        ]
    out += [
        Case("bare file show missing s1", "/files/999999", "s1", accept="text/html"),
        Case("bare file show own json s1", f"/files/{s['u_file']}", "s1"),
    ]
    return out

SETS["files_tail"] = files_tail

REORDER_ROWS = lambda s: "SELECT id, folder_id, position, updated_at FROM attachments ORDER BY id; SELECT id, position FROM folders ORDER BY id"

def reorder_tail(s):
    c, g, sub, f1, f2 = s["course"], s["group"], s["c_sub"], s["c_sub_file"], s["c_sub_file2"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out.append(Case(f"reorder course sub {who}", f"/courses/{c}/files/reorder", who, "POST",
                        form={"folder_id": str(sub), "order": f"{f2},{f1}"}, write=(who == "teacher"), rows=REORDER_ROWS))
    out += [
        Case("reorder course root (sub folders) teacher", f"/courses/{c}/files/reorder", "teacher", "POST",
             form={"folder_id": str(s["c_root"]), "order": f"{s['c_hidden']},{s['c_file']}"}, write=True, rows=REORDER_ROWS),
        Case("reorder course sub junk ids teacher", f"/courses/{c}/files/reorder", "teacher", "POST",
             form={"folder_id": str(sub), "order": f"x,{f2},{f2},-3,999999"}, write=True, rows=REORDER_ROWS),
        Case("reorder course sub no order teacher", f"/courses/{c}/files/reorder", "teacher", "POST",
             form={"folder_id": str(sub)}, write=True, rows=REORDER_ROWS),
        Case("reorder wrong context folder teacher", f"/courses/{c}/files/reorder", "teacher", "POST",
             form={"folder_id": str(s["g_root"]), "order": ""}),
        Case("reorder group s1", f"/groups/{g}/files/reorder", "s1", "POST",
             form={"folder_id": str(s["g_root"]), "order": f"{s['g_locked']},{s['g_file']}"}, write=True, rows=REORDER_ROWS),
        Case("reorder group teacher", f"/groups/{g}/files/reorder", "teacher", "POST",
             form={"folder_id": str(s["g_root"]), "order": f"{s['g_locked']},{s['g_file']}"}, write=True, rows=REORDER_ROWS),
        Case("reorder user own s1", f"/users/{s['s1_id']}/files/reorder", "s1", "POST",
             form={"folder_id": str(s["u_root"]), "order": str(s["u_file"])}, write=True, rows=REORDER_ROWS),
        Case("reorder user other teacher", f"/users/{s['s1_id']}/files/reorder", "teacher", "POST",
             form={"folder_id": str(s["u_root"]), "order": str(s["u_file"])}, rows=REORDER_ROWS),
        Case("reorder account admin", f"/accounts/{s['root']}/files/reorder", "admin", "POST",
             form={"folder_id": "999999"}),
    ]
    return out

SETS["reorder_tail"] = reorder_tail
