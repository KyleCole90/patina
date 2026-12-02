"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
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

J = {"X-Requested-With": "XMLHttpRequest", "Accept": "application/json"}
JSON_H = {"Accept": "application/json"}

def redirects(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out += [Case(f"inbox {who}", "/inbox", who),
                Case(f"appointment_groups index {who}", "/appointment_groups", who),
                Case(f"appointment_groups show {who}", f"/appointment_groups/{s['ag']}", who),
                Case(f"appointment_groups show unpublished {who}", f"/appointment_groups/{s['ag_unpub']}", who),
                Case(f"appointment_groups show later {who}", f"/appointment_groups/{s['ag2']}", who)]
        for sc in ["unread", "starred", "sent", "archived"]:
            out.append(Case(f"conversations/{sc} {who}", f"/conversations/{sc}", who))
    out.append(Case("conversations/sent bad filter_mode", "/conversations/sent?filter_mode=x", "s1"))
    out.append(Case("appointment_groups show missing", "/appointment_groups/999999", "s1"))
    return out

def conversations(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        for xhr in [False, True]:
            h = J if xhr else {}
            out += [Case(f"show conv {who} xhr={xhr}", f"/conversations/{s['conv']}", who, headers=h),
                    Case(f"show archived {who} xhr={xhr}", f"/conversations/{s['conv_archived']}", who, headers=h),
                    Case(f"batches {who} xhr={xhr}", "/conversations/batches", who, headers=h)]
    out.append(Case("show conv message param", f"/conversations/{s['conv']}?message=hi%20there", "s1"))
    out.append(Case("show conv format json", f"/conversations/{s['conv']}?format=json", "s1"))
    cp = lambda s: f"SELECT user_id, conversation_id, workflow_state, label, subscribed, message_count, tags, last_message_at, updated_at FROM conversation_participants ORDER BY id"
    msgs = lambda s: "SELECT conversation_id, author_id, body, generated FROM conversation_messages ORDER BY id"
    for who in ["s1", "outsider", None]:
        out += [Case(f"update star {who}", f"/conversations/{s['conv']}", who, "PUT", J, {"conversation[starred]": "1"}, True, cp),
                Case(f"mark_all_as_read {who}", "/conversations/mark_all_as_read", who, "POST", J, {}, True, cp),
                Case(f"add_message {who}", f"/conversations/{s['conv']}/add_message", who, "POST", J, {"body": "a reply"}, True, msgs),
                Case(f"destroy {who}", f"/conversations/{s['conv']}", who, "DELETE", J, None, True, cp)]
    out += [Case("add_recipients teacher", f"/conversations/{s['conv']}/add_recipients", "teacher", "POST", J,
                 {"recipients[]": [str(s['s2_user'])]}, True, cp),
            Case("remove_messages s1", f"/conversations/{s['conv']}/remove_messages", "s1", "POST", J,
                 {"remove[]": [str(s['conv_msg'])]}, True, cp)]
    return out

def groupshow(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out += [Case(f"group show {who}", f"/groups/{s['group']}", who),
                Case(f"course group show {who}", f"/courses/{s['course']}/groups/{s['group']}", who),
                Case(f"account group show {who}", f"/accounts/{s['account']}/groups/{s['acct_group']}", who),
                Case(f"section event show {who}", f"/course_sections/{s['section']}/calendar_events/{s['event']}", who)]
    out += [Case("course group show wrong course", f"/courses/999/groups/{s['group']}", "teacher"),
            Case("course group show account group", f"/courses/{s['course']}/groups/{s['acct_group']}", "teacher"),
            Case("section event missing", f"/course_sections/{s['section']}/calendar_events/99999", "teacher"),
            Case("section missing", f"/course_sections/9999/calendar_events/{s['event']}", "teacher")]
    return out

def cal_writes(s):
    ce_rows = ("SELECT id, title, context_type, context_id, workflow_state, user_id, time_zone_edited, "
               "start_at, end_at, deleted_at FROM calendar_events ORDER BY id; "
               "SELECT user_id, context_type, context_id, asset_code, action_level, view_score, participate_score, "
               "membership_type, display_name FROM asset_user_accesses ORDER BY id; "
               "SELECT versionable_type, versionable_id, number FROM versions ORDER BY id")
    out = []
    ctxs = [
        ("course", f"/courses/{s['course']}/calendar_events", s["event"], "teacher"),
        ("group", f"/groups/{s['group']}/calendar_events", s["group_event"], "teacher"),
        ("user", f"/users/{s['teacher_u']}/calendar_events", s["user_event"], "teacher"),
        ("account", f"/accounts/{s['account']}/calendar_events", s["acct_event"], "admin"),
    ]
    for label, base, eid, actor in ctxs:
        out += [
            Case(f"cal create {label} json {actor}", base, actor, "POST", J,
                 {"calendar_event[title]": f"New {label}", "calendar_event[start_at]": "2026-05-12T10:00:00Z",
                  "calendar_event[end_at]": "2026-05-12T11:00:00Z"}, True, ce_rows),
            Case(f"cal create {label} html {actor}", base, actor, "POST", {},
                 {"calendar_event[title]": f"New HTML {label}"}, True, ce_rows),
            Case(f"cal update {label} PUT json {actor}", f"{base}/{eid}", actor, "PUT", J,
                 {"calendar_event[title]": f"Upd {label}"}, True, ce_rows),
            Case(f"cal update {label} PATCH html {actor}", f"{base}/{eid}", actor, "PATCH", {},
                 {"calendar_event[title]": f"Patch {label}"}, True, ce_rows),
            Case(f"cal destroy {label} json {actor}", f"{base}/{eid}", actor, "DELETE", J, None, True, ce_rows),
            Case(f"cal destroy {label} html {actor}", f"{base}/{eid}", actor, "DELETE", {}, None, True, ce_rows),
        ]
    # Refused user + logged out
    for who in ["outsider", None]:
        out += [
            Case(f"cal create course {who}", f"/courses/{s['course']}/calendar_events", who, "POST", J,
                 {"calendar_event[title]": "Denied"}, True, ce_rows),
            Case(f"cal update course {who}", f"/courses/{s['course']}/calendar_events/{s['event']}", who, "PUT", J,
                 {"calendar_event[title]": "Denied"}, True, ce_rows),
            Case(f"cal destroy course {who}", f"/courses/{s['course']}/calendar_events/{s['event']}", who, "DELETE", J,
                 None, True, ce_rows),
        ]
    return out

def group_writes(s):
    g_rows = ("SELECT id, name, context_type, context_id, group_category_id, workflow_state, deleted_at "
              "FROM groups ORDER BY id; "
              "SELECT id, group_id, user_id, workflow_state, moderator FROM group_memberships ORDER BY id; "
              "SELECT versionable_type, versionable_id, number FROM versions ORDER BY id")
    out = [
        Case("groups POST /groups course_id", f"/groups?course_id={s['course']}", "teacher", "POST", J,
             {"group[name]": "Root Created", "group[group_category_id]": str(s['cat'])}, True, g_rows),
        Case("groups POST /accounts/:id/groups json", f"/accounts/{s['account']}/groups", "admin", "POST", J,
             {"group[name]": "Acct Created", "group[group_category_id]": str(s['acct_cat'])}, True, g_rows),
        Case("groups POST /accounts/:id/groups html", f"/accounts/{s['account']}/groups", "admin", "POST", {},
             {"group[name]": "Acct HTML", "group[group_category_id]": str(s['acct_cat'])}, True, g_rows),
        Case("groups PUT /groups/:id json", f"/groups/{s['group']}", "teacher", "PUT", J,
             {"group[name]": "Team Renamed"}, True, g_rows),
        Case("groups PATCH /groups/:id html", f"/groups/{s['group']}", "teacher", "PATCH", {},
             {"group[name]": "Team Patched"}, True, g_rows),
        Case("groups PUT /courses/:c/groups/:id", f"/courses/{s['course']}/groups/{s['group']}", "teacher", "PUT", J,
             {"group[name]": "Course Group Renamed"}, True, g_rows),
        Case("groups PATCH /courses/:c/groups/:id", f"/courses/{s['course']}/groups/{s['group']}", "teacher", "PATCH", J,
             {"group[name]": "Course Group Patched"}, True, g_rows),
        Case("groups PUT /accounts/:a/groups/:id", f"/accounts/{s['account']}/groups/{s['acct_group']}", "admin", "PUT", J,
             {"group[name]": "Acct Group Renamed"}, True, g_rows),
        Case("groups PATCH /accounts/:a/groups/:id", f"/accounts/{s['account']}/groups/{s['acct_group']}", "admin", "PATCH", J,
             {"group[name]": "Acct Group Patched"}, True, g_rows),
        Case("groups DELETE /groups/:id json", f"/groups/{s['group']}", "teacher", "DELETE", J, None, True, g_rows),
        Case("groups DELETE /courses/:c/groups/:id html", f"/courses/{s['course']}/groups/{s['group']}", "teacher", "DELETE", {}, None, True, g_rows),
        Case("groups DELETE /accounts/:a/groups/:id json", f"/accounts/{s['account']}/groups/{s['acct_group']}", "admin", "DELETE", J, None, True, g_rows),
        Case("groups POST add_user", f"/groups/{s['group']}/add_user", "teacher", "POST", J,
             {"user_id": str(s['s2_u'])}, True, g_rows),
        Case("groups DELETE remove_user", f"/groups/{s['group']}/remove_user/{s['s1_u']}", "teacher", "DELETE", J,
             None, True, g_rows),
    ]
    for who in ["outsider", None]:
        out += [
            Case(f"groups POST /accounts/:id/groups {who}", f"/accounts/{s['account']}/groups", who, "POST", J,
                 {"group[name]": "Denied"}, True, g_rows),
            Case(f"groups PUT /groups/:id {who}", f"/groups/{s['group']}", who, "PUT", J,
                 {"group[name]": "Denied"}, True, g_rows),
            Case(f"groups DELETE /groups/:id {who}", f"/groups/{s['group']}", who, "DELETE", J, None, True, g_rows),
            Case(f"groups POST add_user {who}", f"/groups/{s['group']}/add_user", who, "POST", J,
                 {"user_id": str(s['s2_u'])}, True, g_rows),
            Case(f"groups DELETE remove_user {who}", f"/groups/{s['group']}/remove_user/{s['s1_u']}", who, "DELETE", J,
                 None, True, g_rows),
        ]
    return out

def cat_writes(s):
    gc_rows = ("SELECT id, context_type, context_id, name, deleted_at, non_collaborative FROM group_categories ORDER BY id; "
               "SELECT id, group_category_id, course_id, workflow_state FROM group_and_membership_importers ORDER BY id; "
               "SELECT context_type, context_id, display_name, filename, content_type, file_state, size, md5 FROM attachments ORDER BY id; "
               "SELECT context_type, context_id, tag, completion, workflow_state FROM progresses ORDER BY id; "
               "SELECT tag, strand FROM delayed_jobs ORDER BY id; "
               "SELECT versionable_type, versionable_id, number FROM versions ORDER BY id")
    csv_hdr = {"Accept": "application/json", "Content-Type": "text/csv"}
    csv_body = "name,user_id,login_id,sections,group_name,canvas_group_id\n"
    out = [
        Case("gc web index unauth", f"/group_categories?course_id={s['course']}", "outsider", "GET", JSON_H),
        Case("gc web index logged out", "/group_categories", None, "GET", JSON_H),
        Case("gc web show teacher", f"/group_categories/{s['cat']}", "teacher", "GET", JSON_H),
        Case("gc web show outsider", f"/group_categories/{s['cat']}", "outsider", "GET", JSON_H),
        Case("gc web show logged out", f"/group_categories/{s['cat']}", None, "GET", J),
        Case("gc POST /courses/:c/group_categories", f"/courses/{s['course']}/group_categories", "teacher", "POST", J,
             {"category[name]": "Labs"}, True, gc_rows),
        Case("gc POST /accounts/:a/group_categories", f"/accounts/{s['account']}/group_categories", "admin", "POST", J,
             {"category[name]": "Org Teams"}, True, gc_rows),
        Case("gc POST /group_categories?course_id", f"/group_categories?course_id={s['course']}", "teacher", "POST", J,
             {"category[name]": "Root Cat"}, True, gc_rows),
        Case("gc PUT /group_categories/:id", f"/group_categories/{s['cat']}", "teacher", "PUT", J,
             {"category[name]": "Projects PUT"}, True, gc_rows),
        Case("gc PATCH /group_categories/:id", f"/group_categories/{s['cat']}", "teacher", "PATCH", J,
             {"category[name]": "Projects PATCH"}, True, gc_rows),
        Case("gc PUT /courses/:c/group_categories/:id", f"/courses/{s['course']}/group_categories/{s['cat']}", "teacher", "PUT", J,
             {"category[name]": "Course Cat PUT"}, True, gc_rows),
        Case("gc PATCH /courses/:c/group_categories/:id", f"/courses/{s['course']}/group_categories/{s['cat']}", "teacher", "PATCH", J,
             {"category[name]": "Course Cat PATCH"}, True, gc_rows),
        Case("gc PUT /accounts/:a/group_categories/:id", f"/accounts/{s['account']}/group_categories/{s['acct_cat']}", "admin", "PUT", J,
             {"category[name]": "Acct Cat PUT"}, True, gc_rows),
        Case("gc PATCH /accounts/:a/group_categories/:id", f"/accounts/{s['account']}/group_categories/{s['acct_cat']}", "admin", "PATCH", J,
             {"category[name]": "Acct Cat PATCH"}, True, gc_rows),
        Case("gc DELETE /group_categories/:id", f"/group_categories/{s['cat']}", "teacher", "DELETE", J, None, True, gc_rows),
        Case("gc DELETE /courses/:c/group_categories/:id", f"/courses/{s['course']}/group_categories/{s['cat']}", "teacher", "DELETE", J, None, True, gc_rows),
        Case("gc DELETE /accounts/:a/group_categories/:id", f"/accounts/{s['account']}/group_categories/{s['acct_cat']}", "admin", "DELETE", J, None, True, gc_rows),
        Case("gc import raw csv", f"/api/v1/group_categories/{s['cat']}/import", "teacher", "POST", csv_hdr, None, True, gc_rows, csv_body),
        Case("gc import_tags raw csv", f"/api/v1/courses/{s['course']}/group_categories/import_tags", "teacher", "POST", csv_hdr, None, True, gc_rows, csv_body),
    ]
    for who in ["outsider", None]:
        out += [
            Case(f"gc POST course {who}", f"/courses/{s['course']}/group_categories", who, "POST", J,
                 {"category[name]": "Denied"}, True, gc_rows),
            Case(f"gc PUT {who}", f"/group_categories/{s['cat']}", who, "PUT", J,
                 {"category[name]": "Denied"}, True, gc_rows),
            Case(f"gc DELETE {who}", f"/group_categories/{s['cat']}", who, "DELETE", J, None, True, gc_rows),
            Case(f"gc import {who}", f"/api/v1/group_categories/{s['cat']}/import", who, "POST", csv_hdr, None, True, gc_rows, csv_body),
            Case(f"gc import_tags {who}", f"/api/v1/courses/{s['course']}/group_categories/import_tags", who, "POST", csv_hdr, None, True, gc_rows, csv_body),
        ]
    return out

def cc_writes(s):
    cc_rows = ("SELECT id, user_id, path, path_type, workflow_state, bounce_count FROM communication_channels ORDER BY id; "
               "SELECT tag, handler FROM delayed_jobs WHERE tag LIKE '%BulkActions%' ORDER BY id; "
               "SELECT versionable_type, versionable_id, number FROM versions ORDER BY id")
    out = [
        # Reports (reads)
        Case("cc bounced report json admin", f"/api/v1/accounts/{s['account']}/bounced_communication_channels", "admin", "GET", JSON_H),
        Case("cc bounced report csv admin", f"/api/v1/accounts/{s['account']}/bounced_communication_channels.csv", "admin", "GET", {"Accept": "text/csv"}),
        Case("cc unconfirmed report json admin", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels", "admin", "GET", JSON_H),
        Case("cc unconfirmed report csv admin", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels.csv", "admin", "GET", {"Accept": "text/csv"}),
        Case("cc bounced report outsider", f"/api/v1/accounts/{s['account']}/bounced_communication_channels", "outsider", "GET", JSON_H),
        Case("cc bounced report logged out", f"/api/v1/accounts/{s['account']}/bounced_communication_channels", None, "GET", JSON_H),
        Case("cc unconfirmed report outsider", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels", "outsider", "GET", JSON_H),
        Case("cc unconfirmed report logged out", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels", None, "GET", JSON_H),
        # Writes
        Case("cc web destroy teacher", f"/communication_channels/{s['teacher_cc2']}", "teacher", "DELETE", J, None, True, cc_rows),
        Case("cc web destroy outsider", f"/communication_channels/{s['teacher_cc2']}", "outsider", "DELETE", J, None, True, cc_rows),
        Case("cc web destroy logged out", f"/communication_channels/{s['teacher_cc2']}", None, "DELETE", J, None, True, cc_rows),
        Case("cc delete_push_token s1", "/api/v1/users/self/communication_channels/push", "s1", "DELETE", JSON_H,
             {"push_token": "tok-none"}, True, cc_rows),
        Case("cc delete_push_token outsider 404", "/api/v1/users/self/communication_channels/push", "outsider", "DELETE", JSON_H,
             {"push_token": "tok-none"}, True, cc_rows),
        Case("cc delete_push_token logged out", "/api/v1/users/self/communication_channels/push", None, "DELETE", JSON_H,
             {"push_token": "tok-none"}, True, cc_rows),
        Case("cc reset_bounce_count admin", f"/api/v1/users/{s['s1_u']}/communication_channels/{s['s1_bounced']}", "admin", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc reset_bounce_count outsider", f"/api/v1/users/{s['s1_u']}/communication_channels/{s['s1_bounced']}", "outsider", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc reset_bounce_count logged out", f"/api/v1/users/{s['s1_u']}/communication_channels/{s['s1_bounced']}", None, "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_reset admin", f"/api/v1/accounts/{s['account']}/bounced_communication_channels/reset", "admin", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_reset outsider", f"/api/v1/accounts/{s['account']}/bounced_communication_channels/reset", "outsider", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_reset logged out", f"/api/v1/accounts/{s['account']}/bounced_communication_channels/reset", None, "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_confirm admin", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels/confirm", "admin", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_confirm outsider", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels/confirm", "outsider", "POST", JSON_H,
             {}, True, cc_rows),
        Case("cc bulk_confirm logged out", f"/api/v1/accounts/{s['account']}/unconfirmed_communication_channels/confirm", None, "POST", JSON_H,
             {}, True, cc_rows),
    ]
    return out

def undelete(s):
    u_rows = ("SELECT id, name, deleted_at FROM group_categories ORDER BY id; "
              "SELECT id, name, workflow_state FROM assignment_groups ORDER BY id; "
              "SELECT versionable_type, versionable_id, number FROM versions ORDER BY id")
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        out += [
            Case(f"course undelete_index {who}", f"/courses/{s['course']}/undelete", who),
            Case(f"group undelete_index {who}", f"/groups/{s['group']}/undelete", who),
        ]
    out += [
        Case("course undelete group_category teacher", f"/courses/{s['course']}/undelete/group_category_{s['del_cat']}",
             "teacher", "POST", J, {}, True, u_rows),
        Case("course undelete assignment_group teacher", f"/courses/{s['course']}/undelete/assignment_group_{s['del_ag']}",
             "teacher", "POST", J, {}, True, u_rows),
        Case("course undelete group_category outsider", f"/courses/{s['course']}/undelete/group_category_{s['del_cat']}",
             "outsider", "POST", J, {}, True, u_rows),
        Case("course undelete group_category logged out", f"/courses/{s['course']}/undelete/group_category_{s['del_cat']}",
             None, "POST", J, {}, True, u_rows),
        Case("group undelete outsider", f"/groups/{s['group']}/undelete/wiki_page_999",
             "outsider", "POST", J, {}, True, u_rows),
        Case("group undelete logged out", f"/groups/{s['group']}/undelete/wiki_page_999",
             None, "POST", J, {}, True, u_rows),
    ]
    return out

def b2_pages(s):
    gm_rows = "SELECT id, group_id, user_id, workflow_state FROM group_memberships ORDER BY id"
    out = [
        # Announcements (3)
        Case("group ann show teacher", f"/groups/{s['group']}/announcements/{s['group_ann']}", "teacher"),
        Case("group ann show s1", f"/groups/{s['group']}/announcements/{s['group_ann']}", "s1"),
        Case("group ann show outsider", f"/groups/{s['group']}/announcements/{s['group_ann']}", "outsider"),
        Case("group ann show logged out", f"/groups/{s['group']}/announcements/{s['group_ann']}", None),
        Case("acct ann index admin", f"/accounts/{s['account']}/announcements", "admin"),
        Case("acct ann index outsider", f"/accounts/{s['account']}/announcements", "outsider"),
        Case("acct ann index logged out", f"/accounts/{s['account']}/announcements", None),
        Case("acct ann show admin", f"/accounts/{s['account']}/announcements/1", "admin"),
        Case("acct ann show logged out", f"/accounts/{s['account']}/announcements/1", None),
        # Calendar events HTML + JSON (7)
        Case("group cal show html teacher", f"/groups/{s['group']}/calendar_events/{s['group_event']}", "teacher"),
        Case("group cal show json teacher", f"/groups/{s['group']}/calendar_events/{s['group_event']}", "teacher", "GET", J),
        Case("group cal show outsider", f"/groups/{s['group']}/calendar_events/{s['group_event']}", "outsider"),
        Case("group cal show logged out", f"/groups/{s['group']}/calendar_events/{s['group_event']}", None),
        Case("group cal new teacher", f"/groups/{s['group']}/calendar_events/new", "teacher"),
        Case("group cal new outsider", f"/groups/{s['group']}/calendar_events/new", "outsider"),
        Case("group cal new logged out", f"/groups/{s['group']}/calendar_events/new", None),
        Case("group cal edit teacher", f"/groups/{s['group']}/calendar_events/{s['group_event']}/edit", "teacher"),
        Case("group cal edit outsider", f"/groups/{s['group']}/calendar_events/{s['group_event']}/edit", "outsider"),
        Case("user cal show html teacher", f"/users/{s['teacher_u']}/calendar_events/{s['user_event']}", "teacher"),
        Case("user cal show json teacher", f"/users/{s['teacher_u']}/calendar_events/{s['user_event']}", "teacher", "GET", J),
        Case("user cal show outsider", f"/users/{s['teacher_u']}/calendar_events/{s['user_event']}", "outsider"),
        Case("user cal show logged out", f"/users/{s['teacher_u']}/calendar_events/{s['user_event']}", None),
        Case("acct cal show html admin", f"/accounts/{s['account']}/calendar_events/{s['acct_event']}", "admin"),
        Case("acct cal show json admin", f"/accounts/{s['account']}/calendar_events/{s['acct_event']}", "admin", "GET", J),
        Case("acct cal show outsider", f"/accounts/{s['account']}/calendar_events/{s['acct_event']}", "outsider"),
        Case("acct cal new admin", f"/accounts/{s['account']}/calendar_events/new", "admin"),
        Case("acct cal new outsider", f"/accounts/{s['account']}/calendar_events/new", "outsider"),
        Case("acct cal edit admin", f"/accounts/{s['account']}/calendar_events/{s['acct_event']}/edit", "admin"),
        Case("acct cal edit outsider", f"/accounts/{s['account']}/calendar_events/{s['acct_event']}/edit", "outsider"),
        # Groups web reads/pages (7)
        Case("group members teacher", f"/groups/{s['group']}/members", "teacher", "GET", J),
        Case("group members s1", f"/groups/{s['group']}/members", "s1", "GET", J),
        Case("group members outsider", f"/groups/{s['group']}/members", "outsider", "GET", J),
        Case("group members logged out", f"/groups/{s['group']}/members", None, "GET", J),
        Case("unassigned course teacher", f"/courses/{s['course']}/group_unassigned_members?category_id={s['cat']}", "teacher", "GET", J),
        Case("unassigned course no_html", f"/courses/{s['course']}/group_unassigned_members?category_id={s['cat']}&no_html=1", "teacher", "GET", J),
        Case("unassigned course 404", f"/courses/{s['course']}/group_unassigned_members?category_id=999", "teacher", "GET", J),
        Case("unassigned course outsider", f"/courses/{s['course']}/group_unassigned_members?category_id={s['cat']}", "outsider", "GET", J),
        Case("unassigned course logged out", f"/courses/{s['course']}/group_unassigned_members?category_id={s['cat']}", None, "GET", J),
        Case("unassigned acct admin", f"/accounts/{s['account']}/group_unassigned_members?category_id={s['acct_cat']}", "admin", "GET", J),
        Case("unassigned acct 404", f"/accounts/{s['account']}/group_unassigned_members?category_id=999", "admin", "GET", J),
        Case("unassigned acct outsider", f"/accounts/{s['account']}/group_unassigned_members?category_id={s['acct_cat']}", "outsider", "GET", J),
        Case("unassigned acct logged out", f"/accounts/{s['account']}/group_unassigned_members?category_id={s['acct_cat']}", None, "GET", J),
        Case("groups new root teacher", "/groups/new", "teacher"),
        Case("groups new root logged out", "/groups/new", None),
        Case("groups new course teacher", f"/courses/{s['course']}/groups/new", "teacher"),
        Case("groups new course outsider", f"/courses/{s['course']}/groups/new", "outsider"),
        Case("groups new course logged out", f"/courses/{s['course']}/groups/new", None),
        Case("groups new acct admin", f"/accounts/{s['account']}/groups/new", "admin"),
        Case("groups new acct outsider", f"/accounts/{s['account']}/groups/new", "outsider"),
        # accept_invitation (writes)
        Case("accept_invitation html s2", f"/groups/{s['group']}/accept_invitation/{s['invite_uuid']}", "s2", "GET", {}, None, True, gm_rows),
        Case("accept_invitation json s2", f"/groups/{s['group']}/accept_invitation/{s['invite_uuid']}", "s2", "GET", J, None, True, gm_rows),
        Case("accept_invitation bad uuid json", f"/groups/{s['group']}/accept_invitation/baduuid", "s2", "GET", J),
        Case("accept_invitation bad uuid html", f"/groups/{s['group']}/accept_invitation/baduuid", "s2"),
        Case("accept_invitation logged out", f"/groups/{s['group']}/accept_invitation/{s['invite_uuid']}", None),
        # Context pages (4)
        Case("object_snippet good", "/object_snippet", None, "POST", {}, {"object_data": s["snippet_b64"], "s": s["snippet_sig"]}),
        Case("object_snippet bad sig", "/object_snippet", None, "POST", {}, {"object_data": s["snippet_b64"], "s": "bad"}),
        Case("object_snippet missing", "/object_snippet", "teacher", "POST", {}, {}),
        Case("group roster_user member teacher", f"/groups/{s['group']}/users/{s['s1_u']}", "teacher"),
        Case("group roster_user member s1", f"/groups/{s['group']}/users/{s['s1_u']}", "s1"),
        Case("group roster_user nonmember", f"/groups/{s['group']}/users/{s['s2_u']}", "teacher"),
        Case("group roster_user outsider", f"/groups/{s['group']}/users/{s['s1_u']}", "outsider"),
        Case("group roster_user logged out", f"/groups/{s['group']}/users/{s['s1_u']}", None),
        Case("course usage json teacher", f"/courses/{s['course']}/users/{s['s1_u']}/usage", "teacher", "GET", J),
        Case("course usage html teacher", f"/courses/{s['course']}/users/{s['s1_u']}/usage", "teacher"),
        Case("course usage json outsider", f"/courses/{s['course']}/users/{s['s1_u']}/usage", "outsider", "GET", J),
        Case("course usage html outsider", f"/courses/{s['course']}/users/{s['s1_u']}/usage", "outsider"),
        Case("course usage logged out", f"/courses/{s['course']}/users/{s['s1_u']}/usage", None),
        Case("group usage json admin", f"/groups/{s['group']}/users/{s['s1_u']}/usage", "admin", "GET", J),
        Case("group usage html admin", f"/groups/{s['group']}/users/{s['s1_u']}/usage", "admin"),
        Case("group usage outsider", f"/groups/{s['group']}/users/{s['s1_u']}/usage", "outsider", "GET", J),
        Case("group usage logged out", f"/groups/{s['group']}/users/{s['s1_u']}/usage", None),
        # Communication channels web reads (2)
        Case("pseudonyms register pending", f"/pseudonyms/1/register/{s['pending_nonce']}", None),
        Case("pseudonyms register bad nonce", "/pseudonyms/1/register/notanonce", None),
        Case("cc web index no uid", "/communication_channels", "teacher", "GET", J),
        Case("cc web index self", f"/communication_channels?user_id={s['teacher_u']}", "teacher", "GET", J),
        Case("cc web index unauth", f"/communication_channels?user_id={s['s1_u']}", "outsider", "GET", J),
        Case("cc web index logged out", f"/communication_channels?user_id={s['s1_u']}", None, "GET", J),
    ]
    return out

def b3_feeds(s):
    return [
        Case("groups feed atom", f"/feeds/groups/group_{s['group_uuid']}.atom", None),
        Case("groups feed no ext", f"/feeds/groups/group_{s['group_uuid']}", None),
        Case("groups feed outsider", f"/feeds/groups/group_{s['group_uuid']}.atom", "outsider"),
        Case("groups feed bad uuid", "/feeds/groups/group_baduuid.atom", None),
        Case("conversations feed atom", f"/feeds/conversations/user_{s['teacher_uuid']}.atom", None),
        Case("conversations feed no ext", f"/feeds/conversations/user_{s['teacher_uuid']}", None),
        Case("conversations feed outsider", f"/feeds/conversations/user_{s['teacher_uuid']}.atom", "outsider"),
        Case("conversations feed bad uuid", "/feeds/conversations/user_baduuid.atom", None),
    ]

SETS = {
    "groupshow": groupshow,
    "redirects": redirects,
    "conversations": conversations,
    "cal_writes": cal_writes,
    "group_writes": group_writes,
    "cat_writes": cat_writes,
    "cc_writes": cc_writes,
    "undelete": undelete,
    "b2_pages": b2_pages,
    "b3_feeds": b3_feeds,
}
