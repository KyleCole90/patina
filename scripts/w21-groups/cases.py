"""Gate 1 case sets for w21 groups (Batches 1, 2, 3). Every set has authorized,
refused and logged-out requests."""
from dataclasses import dataclass, field

ER_ROWS = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "text/html"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


def eportfolio_w21(s):
    ep, entry = s["ep"], s["ep_entry"]
    epz = s["ep_zip"]
    atts_q = (
        "SELECT context_type, context_id, display_name, workflow_state, file_state, user_id FROM attachments ORDER BY id;"
        "SELECT tag, priority, strand FROM delayed_jobs ORDER BY id;"
        + ER_ROWS
    )
    out = []
    # export.json fresh + existing zipping + HTML/zip + refused + logged out
    for who in ["s1", "s2", None]:
        out.append(Case(f"ep export.json fresh {who}", f"/eportfolios/{ep}/export.json?compile=1", who, accept="*/*", write=True, rows=atts_q))
        out.append(Case(f"ep export.json existing {who}", f"/eportfolios/{epz}/export.json?compile=1", who, accept="*/*", rows=ER_ROWS))
        out.append(Case(f"ep export html existing {who}", f"/eportfolios/{epz}/export", who, rows=ER_ROWS))
        out.append(Case(f"ep export.zip existing {who}", f"/eportfolios/{epz}/export.zip", who, accept="*/*", rows=ER_ROWS))
    # entries#edit (unregistered route -> 404 legacy_math)
    for who in ["s1", "s2", None]:
        out.append(Case(f"ep entry edit html {who}", f"/eportfolios/{ep}/entries/{entry}/edit", who, rows=ER_ROWS))
        out.append(Case(f"ep entry edit json {who}", f"/eportfolios/{ep}/entries/{entry}/edit", who, accept="application/json", rows=ER_ROWS))
    # entries#attachment HTML 401 & 404
    for who in ["s1", "s2", None]:
        out.append(Case(f"ep att {who}", f"/eportfolios/{ep}/entries/{entry}/files/nouuid", who, rows=ER_ROWS))
        out.append(Case(f"ep att xhr {who}", f"/eportfolios/{ep}/entries/{entry}/files/nouuid", who, accept=JSON, headers=XHR, rows=ER_ROWS))
    out.append(Case("ep att 404 ep s1", f"/eportfolios/999999/entries/{entry}/files/nouuid", "s1", rows=ER_ROWS))
    out.append(Case("ep att 404 ent s1", f"/eportfolios/{ep}/entries/999999/files/nouuid", "s1", rows=ER_ROWS))
    # entry update too-long 422 (HTML + XHR JSON) and valid HTML update
    long_name = "a" * 260
    out.append(Case("ep entry update too-long xhr", f"/eportfolios/{ep}/entries/{entry}", "s1", method="PUT", accept=JSON, headers=XHR, form={"eportfolio_entry[name]": long_name}, write=True, rows=ER_ROWS))
    out.append(Case("ep entry update too-long html", f"/eportfolios/{ep}/entries/{entry}", "s1", method="PUT", form={"eportfolio_entry[name]": long_name}, write=True, rows=ER_ROWS))
    out.append(Case("ep entry update valid html", f"/eportfolios/{ep}/entries/{entry}", "s1", method="PUT", form={"eportfolio_entry[name]": "Renamed"}, write=True, rows="SELECT id, name, slug FROM eportfolio_entries ORDER BY id"))
    # non-atom public_feed 404 + entry by id missing
    out.append(Case("ep feed 404 xml", "/feeds/eportfolios/999999.xml", "s1", accept="*/*", rows=ER_ROWS))
    out.append(Case("ep entry by id missing", f"/eportfolios/{ep}/entries/999999", "s1", rows=ER_ROWS))
    return out


def groups_w21(s):
    c, g = s["course"], s["group"]
    cg, gns = s["comm_grp"], s["g_nostart"]
    out = []
    # Communities membership_pending
    gm = "SELECT group_id, user_id, workflow_state, moderator FROM group_memberships ORDER BY id;" + ER_ROWS
    for who in ["s2", "outsider", None]:
        out.append(Case(f"comm join pending {who}", f"/groups/{cg}?join=1", who, write=True, rows=gm))
    # Active conference notice without started_at
    for who in ["s1", "outsider", None]:
        out.append(Case(f"group conf nostart {who}", f"/courses/{c}/groups/{gns}", who, rows=ER_ROWS))
    # Group web conference create with Web Conference Invitation notification
    conf_rows = (
        "SELECT id, title, conference_type, user_id, context_type, context_id, duration FROM web_conferences ORDER BY id;"
        "SELECT web_conference_id, user_id, participation_type FROM web_conference_participants ORDER BY 1, 2, 3;"
        "SELECT notification_name, user_id, subject, from_name, body, url, workflow_state FROM messages ORDER BY 1, 2, 3;"
        + ER_ROWS
    )
    cform = {"web_conference[title]": "Group Chat", "web_conference[conference_type]": "BigBlueButton", "web_conference[duration]": "60"}
    for who in ["teacher", "outsider", None]:
        out.append(Case(f"group conf create notif {who}", f"/groups/{g}/conferences", who, method="POST", form=cform, write=True, rows=conf_rows))
    # Collaborations create (course + trailing slash + group, EtherPad, invalid type, blank title, refused, logged out)
    col_rows = (
        "SELECT title, description, collaboration_type, type, user_id, context_type, context_id, workflow_state, context_code FROM collaborations ORDER BY id;"
        "SELECT collaboration_id, user_id, group_id FROM collaborators ORDER BY id;"
        "SELECT asset_type, context_type, context_id FROM stream_items ORDER BY id;"
        "SELECT user_id, context_type, context_id, hidden FROM stream_item_instances ORDER BY id;"
        + ER_ROWS
    )
    ep_form = {"collaboration[collaboration_type]": "EtherPad", "collaboration[title]": "My Collab", "collaboration[description]": "hello"}
    for who in ["teacher", "outsider", None]:
        out.append(Case(f"collab create course/ html {who}", f"/courses/{c}/collaborations/", who, method="POST", form=ep_form, write=True, rows=col_rows))
        out.append(Case(f"collab create course json {who}", f"/courses/{c}/collaborations", who, method="POST", accept="application/json", form=ep_form, write=True, rows=col_rows))
    out.append(Case("collab create group html teacher", f"/groups/{g}/collaborations", "teacher", method="POST", form=ep_form, write=True, rows=col_rows))
    out.append(Case("collab create invalid type", f"/courses/{c}/collaborations", "teacher", method="POST", form={"collaboration[collaboration_type]": "Nope", "collaboration[title]": "X"}, write=True, rows=col_rows))
    out.append(Case("collab create blank title html", f"/courses/{c}/collaborations", "teacher", method="POST", form={"collaboration[collaboration_type]": "EtherPad", "collaboration[title]": ""}, write=True, rows=col_rows))
    out.append(Case("collab create blank title json", f"/courses/{c}/collaborations", "teacher", method="POST", accept="application/json", form={"collaboration[collaboration_type]": "EtherPad", "collaboration[title]": ""}, write=True, rows=col_rows))
    return out


def a11y_w21(s):
    c, scans = s["course"], s["scans"]
    issue, pg, tpg = s["a11y_issue"], s["a11y_page"], s["a11y_table_page"]
    out = []
    # Reopen closed scan (scans[2] is closed in w20 seed)
    reopen_rows = (
        "SELECT id, workflow_state, closed_at, issue_count FROM accessibility_resource_scans ORDER BY id;"
        "SELECT tag, priority, strand, singleton, handler FROM delayed_jobs ORDER BY id;"
        + ER_ROWS
    )
    for who in ["teacher", "s1", "outsider", None]:
        out.append(Case(f"reopen closed scan {who}", f"/courses/{c}/accessibility/resource_scan/{scans[2]}/close_issues", who, method="PATCH", accept="application/json", json_body={"close": False}, write=True, rows=reopen_rows))
    # PUT /courses/:c/accessibility_issues/:id (dismiss + resolve with HTML needing Sanitize.clean)
    iss_rows = "SELECT id, workflow_state, updated_by_id FROM accessibility_issues ORDER BY id;SELECT id, issue_count FROM accessibility_resource_scans ORDER BY id;" + ER_ROWS
    for who in ["teacher", "s1", None]:
        out.append(Case(f"put issue dismiss {who}", f"/courses/{c}/accessibility_issues/{issue}", who, method="PUT", accept="application/json", json_body={"workflow_state": "dismissed"}, write=True, rows=iss_rows))
    out.append(Case("put issue resolve sanitize", f"/courses/{c}/accessibility_issues/{issue}", "teacher", method="PUT", accept="application/json", json_body={"workflow_state": "resolved", "value": "<b>Clean</b> alt"}, write=True, rows=iss_rows))
    # Educator course scan + statistics
    ed_rows = "SELECT context_type, context_id, user_id, tag, workflow_state FROM progresses ORDER BY id;SELECT tag, priority, strand, singleton, handler FROM delayed_jobs ORDER BY id;" + ER_ROWS
    for who in ["teacher", "s1", None]:
        out.append(Case(f"educator scan self {who}", "/api/v1/users/self/educator_accessibility_course_scan", who, method="POST", accept="application/json", write=True, rows=ed_rows))
        out.append(Case(f"educator stats self {who}", "/api/v1/users/self/educator_accessibility_course_statistics", who, accept="application/json", rows=ER_ROWS))
    out.append(Case("educator scan other user refused", f"/api/v1/users/{s['s1_id']}/educator_accessibility_course_scan", "teacher", method="POST", accept="application/json", write=True, rows=ed_rows))
    # Generate alt_text & table_caption
    for who in ["teacher", "outsider", None]:
        out.append(Case(f"gen alt bad params {who}", f"/courses/{c}/accessibility/generate/alt_text", who, method="POST", accept="application/json", json_body={"content_type": "Page", "content_id": pg, "path": ""}, write=True, rows=ER_ROWS))
        out.append(Case(f"gen caption bad params {who}", f"/courses/{c}/accessibility/generate/table_caption", who, method="POST", accept="application/json", json_body={"content_type": "Page", "content_id": tpg, "path": ""}, write=True, rows=ER_ROWS))
    out.append(Case("gen caption table cedar", f"/courses/{c}/accessibility/generate/table_caption", "teacher", method="POST", accept="application/json", json_body={"content_type": "Page", "content_id": tpg, "path": "./table[1]"}, write=True, rows=ER_ROWS))
    # Legacy accessibility/issues create & update
    for who in ["teacher", "s1", None]:
        out.append(Case(f"legacy issues create {who}", f"/courses/{c}/accessibility/issues", who, method="POST", accept="application/json", json_body={}, write=True, rows=ER_ROWS))
        out.append(Case(f"legacy issues update {who}", f"/courses/{c}/accessibility/issues", who, method="PATCH", accept="application/json", json_body={"rule": "img-alt", "content_type": "Page", "content_id": pg, "path": "./img[1]", "value": "Fixed alt"}, write=True, rows="SELECT id, body FROM wiki_pages ORDER BY id;" + ER_ROWS))
        out.append(Case(f"legacy issues put {who}", f"/courses/{c}/accessibility/issues", who, method="PUT", accept="application/json", json_body={"rule": "img-alt", "content_type": "Page", "content_id": pg, "path": "./img[1]", "value": "Fixed alt"}, write=True, rows="SELECT id, body FROM wiki_pages ORDER BY id;" + ER_ROWS))
    # Date filter + page past end + invalid/nested filters + preview missing params
    out.append(Case("a11y date filter", f"/courses/{c}/accessibility/resource_scan?filters[fromDate]=2026-05-01&filters[toDate]=2026-05-10", "teacher", accept="application/json", rows=ER_ROWS))
    out.append(Case("a11y page past end", f"/courses/{c}/accessibility/resource_scan?page=99", "teacher", accept="application/json", rows=ER_ROWS))
    out.append(Case("a11y filters scalar", f"/courses/{c}/accessibility/resource_scan?filters=abc", "teacher", accept="application/json", write=True, rows=ER_ROWS))
    out.append(Case("a11y filters nested", f"/courses/{c}/accessibility/resource_scan?filters[foo][bar]=baz", "teacher", accept="application/json", rows=ER_ROWS))
    out.append(Case("a11y preview no rule", f"/courses/{c}/accessibility/preview", "teacher", method="POST", accept="application/json", json_body={"content_type": "Page", "content_id": pg, "path": "./img[1]"}, write=True, rows=ER_ROWS))
    out.append(Case("a11y preview no ctype", f"/courses/{c}/accessibility/preview", "teacher", method="POST", accept="application/json", json_body={"rule": "img-alt", "content_id": pg, "path": "./img[1]"}, write=True, rows=ER_ROWS))
    out.append(Case("a11y preview no path", f"/courses/{c}/accessibility/preview", "teacher", method="POST", accept="application/json", json_body={"rule": "img-alt", "content_type": "Page", "content_id": pg}, write=True, rows=ER_ROWS))
    return out


def ms_sync_w21(s):
    mc, mr, mcd, mdel = s["ms_course"], s["ms_running"], s["ms_cooldown"], s["ms_deleted"]
    ms_rows = (
        "SELECT course_id, workflow_state, job_state, last_error, last_manually_synced_at, root_account_id FROM microsoft_sync_groups ORDER BY id;"
        "SELECT tag, priority, strand, singleton, handler FROM delayed_jobs ORDER BY id;"
        + ER_ROWS
    )
    out = []
    # show (404 missing, 200 existing for teacher & admin, 401 s1 & logged out)
    for who in ["teacher", "admin", "s1", None]:
        out.append(Case(f"ms show missing {who}", f"/api/v1/courses/{mc}/microsoft_sync/group", who, accept="application/json", rows=ER_ROWS))
        out.append(Case(f"ms show running {who}", f"/api/v1/courses/{mr}/microsoft_sync/group", who, accept="application/json", rows=ER_ROWS))
    # create (new, restore deleted, conflict existing, refused, logged out)
    for who in ["teacher", "s1", None]:
        out.append(Case(f"ms create new {who}", f"/api/v1/courses/{mc}/microsoft_sync/group", who, method="POST", accept="application/json", write=True, rows=ms_rows))
    out.append(Case("ms create restore deleted", f"/api/v1/courses/{mdel}/microsoft_sync/group", "teacher", method="POST", accept="application/json", write=True, rows=ms_rows))
    out.append(Case("ms create conflict", f"/api/v1/courses/{mr}/microsoft_sync/group", "teacher", method="POST", accept="application/json", write=True, rows=ms_rows))
    # destroy (existing, missing, refused, logged out)
    for who in ["teacher", "s1", None]:
        out.append(Case(f"ms destroy {who}", f"/api/v1/courses/{mr}/microsoft_sync/group", who, method="DELETE", accept="application/json", write=True, rows=ms_rows))
    out.append(Case("ms destroy missing", f"/api/v1/courses/{mc}/microsoft_sync/group", "teacher", method="DELETE", accept="application/json", write=True, rows=ms_rows))
    # schedule_sync (cooldown refused for teacher, bypassed for admin, running refused, refused, logged out)
    for who in ["teacher", "admin", "s1", None]:
        out.append(Case(f"ms sync cooldown {who}", f"/api/v1/courses/{mcd}/microsoft_sync/schedule_sync", who, method="POST", accept="application/json", write=True, rows=ms_rows))
    out.append(Case("ms sync running", f"/api/v1/courses/{mr}/microsoft_sync/schedule_sync", "teacher", method="POST", accept="application/json", write=True, rows=ms_rows))
    return out


def groups_sweep(s):
    c, g, cat, conf = s["course"], s["group"], s["cat_id"], s["conf"]
    out = []
    bm = f"/api/v1/courses/{c}/group_categories/bulk_manage_differentiation_tag"
    gc_rows = "SELECT id, name, non_collaborative FROM group_categories ORDER BY id;SELECT id, name, group_category_id, max_membership FROM groups ORDER BY id;" + ER_ROWS
    # bulk_manage validations & errors
    for name, who, body in [
        ("bm missing ops", "teacher", {"group_category": {"name": "Tag"}}),
        ("bm missing gc", "teacher", {"operations": {"create": []}}),
        ("bm blank cat", "teacher", {"operations": {"create": []}, "group_category": {"name": ""}}),
        ("bm long cat", "teacher", {"operations": {"create": []}, "group_category": {"name": "a" * 260}}),
        ("bm del no id", "teacher", {"operations": {"delete": [{}]}, "group_category": {"name": "Tag"}}),
        ("bm del 999999", "teacher", {"operations": {"delete": [{"id": 999999}]}, "group_category": {"name": "Tag"}}),
        ("bm create blank", "teacher", {"operations": {"create": [{"name": ""}]}, "group_category": {"name": "Tag"}}),
        ("bm create long", "teacher", {"operations": {"create": [{"name": "a" * 260}]}, "group_category": {"name": "Tag"}}),
        ("bm upd no id", "teacher", {"operations": {"update": [{"name": "X"}]}, "group_category": {"name": "Tag"}}),
        ("bm upd 999999", "teacher", {"operations": {"update": [{"id": 999999, "name": "X"}]}, "group_category": {"name": "Tag"}}),
        ("bm refused s1", "s1", {"operations": {"create": [{"name": "T"}]}, "group_category": {"name": "Tag"}}),
        ("bm logged out", None, {"operations": {"create": [{"name": "T"}]}, "group_category": {"name": "Tag"}}),
    ]:
        out.append(Case(name, bm, who, method="POST", accept="application/json", json_body=body, write=True, rows=gc_rows))
    # group_categories create validations
    for name, who, body in [
        ("gc bad auto_leader", "teacher", {"name": "AutoL", "auto_leader": "bogus"}),
        ("gc bad self_signup_end", "teacher", {"name": "SSE", "self_signup_end_at": "not-a-date"}),
        ("gc unauth sis", "teacher", {"name": "SisTest", "sis_group_category_id": "sis123"}),
        ("gc refused s1", "s1", {"name": "Nope"}),
        ("gc logged out", None, {"name": "Nope"}),
    ]:
        out.append(Case(name, f"/api/v1/courses/{c}/group_categories", who, method="POST", accept="application/json", json_body=body, write=True, rows=gc_rows))
    # groups create & update validations
    for name, method, path, who, body in [
        ("grp create blank", "POST", f"/api/v1/group_categories/{cat}/groups", "teacher", {"name": ""}),
        ("grp create long", "POST", f"/api/v1/group_categories/{cat}/groups", "teacher", {"name": "a" * 260}),
        ("grp create max 1", "POST", f"/api/v1/group_categories/{cat}/groups", "teacher", {"name": "G1", "max_membership": 1}),
        ("grp update blank", "PUT", f"/api/v1/groups/{g}", "teacher", {"name": ""}),
        ("grp update long", "PUT", f"/api/v1/groups/{g}", "teacher", {"name": "a" * 260}),
        ("grp update max 1", "PUT", f"/api/v1/groups/{g}", "teacher", {"max_membership": 1}),
        ("grp update refused", "PUT", f"/api/v1/groups/{g}", "outsider", {"name": "X"}),
        ("grp update logged out", "PUT", f"/api/v1/groups/{g}", None, {"name": "X"}),
    ]:
        out.append(Case(name, path, who, method=method, accept="application/json", json_body=body, write=True, rows=gc_rows))
    # web group missing params / not found
    out.append(Case("web grp add no uid", f"/groups/{g}/add_user", "teacher", method="POST", accept="application/json", json_body={}, write=True, rows=ER_ROWS))
    out.append(Case("web grp rm 999999", f"/groups/{g}/remove_user/999999", "teacher", method="DELETE", accept="application/json", write=True, rows=ER_ROWS))
    out.append(Case("web grp upd no grp", f"/groups/{g}", "teacher", method="PUT", accept="application/json", json_body={}, write=True, rows=ER_ROWS))
    # web_conference validations
    conf_rows = "SELECT id, title, duration FROM web_conferences ORDER BY id;" + ER_ROWS
    for name, method, path, who, body in [
        ("conf create long title", "POST", f"/courses/{c}/conferences", "teacher", {"web_conference": {"conference_type": "BigBlueButton", "title": "a" * 260, "duration": 60}}),
        ("conf create bad dur", "POST", f"/courses/{c}/conferences", "teacher", {"web_conference": {"conference_type": "BigBlueButton", "title": "T", "duration": "abc"}}),
        ("conf create huge dur", "POST", f"/courses/{c}/conferences", "teacher", {"web_conference": {"conference_type": "BigBlueButton", "title": "T", "duration": 100000000}}),
        ("conf update long title", "PUT", f"/courses/{c}/conferences/{conf}", "teacher", {"web_conference": {"title": "a" * 260}}),
        ("conf update bad dur", "PUT", f"/courses/{c}/conferences/{conf}", "teacher", {"web_conference": {"duration": "abc"}}),
    ]:
        out.append(Case(name, path, who, method=method, accept="application/json", json_body=body, write=True, rows=conf_rows))
    return out


SETS = {
    "eportfolio_w21": eportfolio_w21,
    "groups_w21": groups_w21,
    "a11y_w21": a11y_w21,
    "ms_sync_w21": ms_sync_w21,
    "groups_sweep": groups_sweep,
}
