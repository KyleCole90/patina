"""Gate 1 case sets for w22 groups. Every set has authorized, refused and
logged-out requests. Error-raising and writing cases are `write=True` so the
full DB (error_reports included) is diffed."""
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


def batch1(s):
    c, root, g = s["course"], s["root"], s["group"]
    out = []
    W = dict(write=True, rows=ER_ROWS)
    # groups#create (web): params.require(:group), no context, category id ""
    for who in ["teacher", "s1", None]:
        out.append(Case(f"web group create no group param {who}", f"/courses/{c}/groups", who, method="POST", form={"x": "1"}, **W))
        out.append(Case(f"web group create no group param xhr {who}", f"/courses/{c}/groups", who, method="POST", accept=JSON, headers=XHR, form={"x": "1"}, **W))
        out.append(Case(f"root group create no ctx {who}", "/groups", who, method="POST", form={"group[name]": "N"}, **W))
        out.append(Case(f"root group create no ctx no group {who}", "/groups", who, method="POST", form={"x": "1"}, **W))
        out.append(Case(f"root group create no ctx cat {who}", "/groups", who, method="POST", form={"group[name]": "N", "group[group_category_id]": "1"}, **W))
    out.append(Case("web group create blank category", f"/courses/{c}/groups", "teacher", method="POST", accept=JSON, headers=XHR,
                    form={"group[name]": "N", "group[group_category_id]": ""}, write=True, rows="SELECT id, name, group_category_id FROM groups ORDER BY id"))
    # groups#new
    for who in ["teacher", "s1", None]:
        out.append(Case(f"groups new root {who}", "/groups/new", who, **W))
        out.append(Case(f"groups new root course_id {who}", f"/groups/new?course_id={c}", who, **W))
        out.append(Case(f"groups new root account_id {who}", f"/groups/new?account_id={root}", who, **W))
        out.append(Case(f"groups new course xhr {who}", f"/courses/{c}/groups/new", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"groups new course json {who}", f"/courses/{c}/groups/new", who, accept="application/json", **W))
    # group_categories web index/show/create without context or HTML
    for who in ["teacher", "s1", None]:
        out.append(Case(f"gc index no ctx {who}", "/group_categories", who, **W))
        out.append(Case(f"gc index no ctx json {who}", "/group_categories", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"gc index html {who}", f"/group_categories?course_id={c}", who, **W))
        out.append(Case(f"gc index json {who}", f"/group_categories?course_id={c}", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"gc index json bad state {who}", f"/group_categories?course_id={c}&collaboration_state=bogus", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"gc index json noncollab {who}", f"/group_categories?course_id={c}&collaboration_state=non_collaborative", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"gc index acct json {who}", f"/group_categories?account_id={root}", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"gc show html {who}", f"/group_categories/{s['cat_id']}", who, **W))
        out.append(Case(f"gc show html missing {who}", "/group_categories/999999", who, **W))
        out.append(Case(f"gc create no ctx {who}", "/group_categories", who, method="POST", form={"category[name]": "X"}, **W))
        out.append(Case(f"gc create no ctx xhr {who}", "/group_categories", who, method="POST", accept=JSON, headers=XHR, form={"category[name]": "X"}, **W))
    # group_categories update/destroy refused as HTML (no badge counts)
    for who in ["s1", None]:
        out.append(Case(f"gc update html refused {who}", f"/group_categories/{s['cat_id']}", who, method="PUT", form={"category[name]": "Z"}, **W))
        out.append(Case(f"gc destroy html refused {who}", f"/group_categories/{s['cat_id']}", who, method="DELETE", **W))
    # unauthorized group pages from MS Office (`fix_ms_office_redirects`)
    for ua in ["Microsoft Office Word/16.0 (Windows)", "ms-office; MSOffice 16", "Word/x.1"]:
        for who in ["outsider", "s4"]:
            out.append(Case(f"ms office group {ua} {who}", f"/groups/{g}", who, headers={"User-Agent": ua}, **W))
            out.append(Case(f"ms office roster {ua} {who}", f"/groups/{g}/users", who, headers={"User-Agent": ua}, **W))
    # groups index HTML: collaboration_state and the @groups-only filters
    for q in ["collaboration_state=non_collaborative", "collaboration_state=all", "collaboration_state=bogus", "collaboration_state=",
              "filter=Lead&user_id=1&section_restricted=1"]:
        for who in ["teacher", "s1", "ta", None]:
            out.append(Case(f"course groups html {q} {who}", f"/courses/{c}/groups?{q}", who, **W))
        for who in ["admin", "teacher"]:
            out.append(Case(f"account groups html {q} {who}", f"/accounts/{root}/groups?{q}", who, **W))
    # context group show: a group outside the context is a 404 in the context
    for who in ["teacher", "s1", None]:
        out.append(Case(f"ctx group missing {who}", f"/courses/{c}/groups/999999", who, **W))
        out.append(Case(f"ctx group other course {who}", f"/courses/{c}/groups/{s['old_g']}", who, **W))
        out.append(Case(f"acct group course group {who}", f"/accounts/{root}/groups/{g}", who, **W))
    # activity_stream on a context ignores the user endpoint's filters
    for who in ["s1", "teacher", None]:
        for q in ["", "?asset_type=Submission", "?notification_categories[]=Discussion&context_code=course_1", "?submission_user_id=1"]:
            out.append(Case(f"group stream {q} {who}", f"/api/v1/groups/{s['uni_g']}/activity_stream{q}", who, accept="application/json"))
            out.append(Case(f"course stream {q} {who}", f"/api/v1/courses/{c}/activity_stream{q}", who, accept="application/json"))
    # unassigned_members: account category (raise), section-restricted TA
    for who in ["admin", "teacher", None]:
        out.append(Case(f"unassigned acct {who}", f"/accounts/{root}/group_unassigned_members?category_id={s['acct_cat']}", who, accept=JSON, headers=XHR, **W))
        out.append(Case(f"unassigned acct page9 {who}", f"/accounts/{root}/group_unassigned_members?category_id={s['acct_cat']}&page=9&no_html=1", who, accept=JSON, headers=XHR, **W))
    for who in ["ta", "teacher", "s1", None]:
        out.append(Case(f"unassigned course {who}", f"/courses/{c}/group_unassigned_members?category_id={s['cat_id']}", who, accept=JSON, headers=XHR, rows=ER_ROWS))
    # groups/index HTML
    for who in ["s1", "teacher", None]:
        out.append(Case(f"groups index {who}", "/groups", who, rows=ER_ROWS))
        out.append(Case(f"groups index course filter {who}", "/groups?context_type=Course", who, rows=ER_ROWS))
        out.append(Case(f"groups index account filter {who}", "/groups?context_type=Account", who, rows=ER_ROWS))
    return out


def batch1w(s):
    c, root = s["course"], s["root"]
    out = []
    mem_rows = ("SELECT id, group_id, user_id, workflow_state, moderator FROM group_memberships ORDER BY id;"
                "SELECT id, leader_id, updated_at FROM groups ORDER BY id;"
                "SELECT id, assignment_id, user_id, workflow_state, cached_due_date FROM submissions ORDER BY id;"
                "SELECT id, updated_at FROM wiki_pages ORDER BY id;" + ER_ROWS)
    # accept_invitation with due dates + auto leader
    for who in ["s2", "outsider", None]:
        out.append(Case(f"accept invitation {who}", f"/groups/{s['lead_g']}/accept_invitation/{s['inv_uuid']}", who, write=True, rows=mem_rows))
        out.append(Case(f"accept invitation json {who}", f"/groups/{s['lead_g']}/accept_invitation/{s['inv_uuid']}", who, accept="application/json", write=True, rows=mem_rows))
    # differentiation tag membership create/update/destroy/destroy_bulk with overrides
    tag = s["tag"]
    for who in ["teacher", "s1", None]:
        out.append(Case(f"tag member create {who}", f"/api/v1/groups/{tag}/memberships", who, method="POST", accept="application/json",
                        form={"user_id": str(s["s2_id"])}, write=True, rows=mem_rows))
        out.append(Case(f"tag member destroy {who}", f"/api/v1/groups/{tag}/users/{s['s1_id']}", who, method="DELETE", accept="application/json",
                        write=True, rows=mem_rows))
        out.append(Case(f"tag destroy_bulk {who}", f"/api/v1/groups/{tag}/memberships/destroy_bulk", who, method="DELETE", accept="application/json",
                        form={"user_ids[]": str(s["s1_id"])}, write=True, rows=mem_rows))
    # restricted self-signup: a student from another section joins
    for who in ["s4", "s2", None]:
        out.append(Case(f"restricted join {who}", f"/api/v1/groups/{s['rgrp']}/memberships", who, method="POST", accept="application/json",
                        form={"user_id": "self"}, write=True, rows=mem_rows))
    # accessibility checker set_locale browser_locale save
    for who in ["teacher", "s1", None]:
        out.append(Case(f"a11y browser_locale {who}", f"/courses/{c}/accessibility/course_scan", who, accept="application/json",
                        headers={"Accept-Language": "en-US,en;q=0.9"}, write=True,
                        rows="SELECT id, browser_locale, updated_at FROM users ORDER BY id;" + ER_ROWS))
    return out


def batch2w(s):
    rows = ("SELECT id, group_id, user_id, workflow_state, moderator FROM group_memberships ORDER BY id;"
            "SELECT id, name, leader_id, max_membership, sis_source_id, stuck_sis_fields, updated_at FROM groups ORDER BY id;"
            "SELECT id, assignment_id, user_id, workflow_state, cached_due_date FROM submissions ORDER BY id;"
            "SELECT id, notification_name, user_id, workflow_state FROM messages ORDER BY id;" + ER_ROWS)
    out = []
    J = dict(accept="application/json", write=True, rows=rows)
    for who in ["teacher", "s1", None]:
        # set_users: due dates, auto leader, mutual exclusion, the invited s2 removed
        # (one newcomer: Rails' order is `DISTINCT users.*` hash order)
        out.append(Case(f"update members lead {who}", f"/api/v1/groups/{s['lead_g']}", who, method="PUT",
                        form={"members[]": [str(s["s4_id"])]}, **J))
        # restricted: s4 shares no section and stays out; comma string form
        out.append(Case(f"update members restricted {who}", f"/api/v1/groups/{s['rgrp']}", who, method="PUT",
                        form={"members": f"{s['s1_id']},{s['s4_id']},{s['s2_id']}"}, **J))
        # full group: max_membership 1 holds s1, so s4 stays out (Rails' `set_users`
        # order is `DISTINCT users.*` hash order, so only one newcomer is order-free)
        out.append(Case(f"update members full {who}", f"/api/v1/groups/{s['lead_g2']}", who, method="PUT",
                        form={"max_membership": "1", "members[]": [str(s["s1_id"]), str(s["s4_id"])]}, **J))
        # stickiness
        out.append(Case(f"update sis name {who}", f"/api/v1/groups/{s['sis_g']}", who, method="PUT", form={"name": "Renamed"}, **J))
        out.append(Case(f"update stuck override false {who}", f"/api/v1/groups/{s['sis_g2']}", who, method="PUT",
                        form={"name": "", "description": "d", "override_sis_stickiness": "false"}, **J))
        out.append(Case(f"update stuck override true {who}", f"/api/v1/groups/{s['sis_g2']}", who, method="PUT",
                        form={"name": "Other", "override_sis_stickiness": "true"}, **J))
        # create with invitees: due dates + auto leader; restricted; full
        out.append(Case(f"create invitees lead {who}", f"/api/v1/group_categories/{s['lead_cat']}/groups", who, method="POST",
                        form={"name": "New Lead", "invitees[]": [str(s["s1_id"]), str(s["s2_id"])]}, **J))
        out.append(Case(f"create invitees restricted {who}", f"/api/v1/group_categories/{s['rcat']}/groups", who, method="POST",
                        form={"name": "New R", "invitees[]": [str(s["s1_id"]), str(s["s4_id"])]}, **J))
        out.append(Case(f"create invitees full {who}", f"/api/v1/group_categories/{s['plain_cat']}/groups", who, method="POST",
                        form={"name": "New Full", "max_membership": "2", "invitees[]": [str(s["s1_id"]), str(s["s2_id"]), str(s["s4_id"])]}, **J))
    # group_categories#create with sis_group_category_id: saved first, then the refusal or raise
    crows = "SELECT id, name, sis_source_id FROM group_categories ORDER BY id;" + ER_ROWS
    for who, sis in [("teacher", "GCT"), ("admin", "GC1"), ("admin", "GC2"), ("s1", "GCS"), (None, "GCN")]:
        out.append(Case(f"gc create sis {sis} {who}", f"/api/v1/courses/{s['course']}/group_categories", who, method="POST",
                        accept="application/json", form={"name": f"Cat {sis}", "sis_group_category_id": sis}, write=True, rows=crows))
    return out


def unverified(s):
    rows = "SELECT id, user_id, name, workflow_state FROM eportfolios ORDER BY id;" + ER_ROWS
    W = dict(write=True, rows=rows)
    out = []
    for who in ["s2", "s1", None]:
        out.append(Case(f"ep user_index {who}", "/dashboard/eportfolios", who, **W))
        out.append(Case(f"ep user_index referer {who}", "/dashboard/eportfolios", who, headers={"Referer": "http://www.example.com/courses"}, **W))
        out.append(Case(f"ep create html {who}", "/eportfolios", who, method="POST", form={"eportfolio[name]": "U"}, **W))
        out.append(Case(f"ep create json {who}", "/eportfolios", who, method="POST", accept=JSON, headers=XHR, form={"eportfolio[name]": "U"}, **W))
        out.append(Case(f"ep api index {who}", f"/api/v1/users/self/eportfolios", who, accept="application/json", **W))
    return out


SETS = {"batch1": batch1, "batch1w": batch1w, "batch2w": batch2w, "unverified": unverified}
