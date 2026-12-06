"""Gate 1 case sets for w18 sentinels-a. Every set has authorized, refused
and logged-out requests where the site has an auth step."""
import json, os, re
from dataclasses import dataclass, field

_HERE = os.path.dirname(os.path.abspath(__file__))
_GQL = os.path.join(_HERE, "..", "..", "crates", "web", "src", "routes", "graphql")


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


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
ER_ROWS = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def rs_doc(file, const):
    src = open(os.path.join(_GQL, file)).read()
    m = re.search(r"const " + const + r': &str = r#"(.*?)"#;', src, re.S)
    return m.group(1)


def json_doc(key):
    return json.load(open(os.path.join(_HERE, "..", "graphql-discussions", "docs.json")))[key]


def gql(name, doc, variables, who="s1", write=False, rows=None):
    op = re.search(r"(?:query|mutation)\s+(\w+)", doc).group(1)
    body = {"operationName": op, "query": doc, "variables": variables}
    return Case(f"gql {op} {name} {who}", "/api/graphql", who, "POST", "application/json",
                {"X-Canvas-Test-Forgery": "0"}, json_body=body, write=write, rows=rows)


def relay(ty, id_):
    import base64
    return base64.b64encode(f"{ty}-{id_}".encode()).decode()


def graphql(s):
    io, da, gr = "ops_inbox_outcomes.rs", "ops_dashboard.rs", "ops_grading.rs"
    out = []
    conv = str(s["conv"])
    msgs = rs_doc(io, "DOC_GET_CONVERSATION_MESSAGES_PLAIN")
    for who in ["s1", "s2", None]:
        for v in [{}, {"conversationID": None}, {"conversationID": "abc"}, {"conversationID": "-1"},
                  {"conversationID": f"0~{conv}"}, {"conversationID": f"{conv}abc"}, {"conversationID": 5},
                  {"conversationID": "abc", "afterMessage": 3}]:
            out.append(gql(f"msgs {json.dumps(v)}", msgs, v, who))
    reply = rs_doc(io, "DOC_REPLY_CONVERSATION_PLAIN")
    for v in [{"conversationID": "abc"}, {"conversationID": "abc", "createdBefore": "nope"},
              {"conversationID": "abc", "participants": ["x"]}, {"conversationID": "999999"}, {}]:
        out.append(gql(f"reply {json.dumps(v)}", reply, v))
    upd = rs_doc(io, "DOC_UPDATE_CONVERSATION_PARTICIPANTS_PLAIN")
    for v in [{}, {"conversationIds": None, "starred": True}, {"conversationIds": conv, "starred": True}]:
        out.append(gql(f"upd {json.dumps(v)}", upd, v, write=True))
    child = rs_doc(io, "DOC_OUTCOMES_CHILD_GROUPS_PLAIN")
    for who in ["teacher", "s1", None]:
        for ty in ["Account", "Course", "LearningOutcomeGroup", "User", "Bogus"]:
            for i in ["abc", "-3", "999999"]:
                out.append(gql(f"child {ty} {i}", child, {"id": i, "type": ty}, who))
        out.append(gql("child course ok", child, {"id": str(s["course"]), "type": "Course"}, who))
    find = rs_doc(io, "DOC_OUTCOMES_FIND_GROUPS_PLAIN")
    base = {"id": str(s["course"]), "type": "Course", "rootGroupId": str(s["a_og"]), "includeGlobalRootGroup": False}
    for who in ["teacher", None]:
        for drop in ["id", "type", "rootGroupId", "includeGlobalRootGroup"]:
            v = {k: x for k, x in base.items() if k != drop}
            out.append(gql(f"find no {drop}", find, v, who))
        for i in ["abc", "999999"]:
            for ty in ["Account", "Course", "Bogus"]:
                out.append(gql(f"find {ty} {i}", find, {**base, "id": i, "type": ty}, who))
        out.append(gql("find ok", find, base, who))
        out.append(gql("find ok global", find, {**base, "includeGlobalRootGroup": True}, who))
    search = rs_doc(io, "DOC_SEARCH_GROUP_OUTCOMES_PLAIN")
    sb = {"id": str(s["c_sub_og"]), "outcomesContextId": str(s["course"]), "outcomesContextType": "Course"}
    for who in ["teacher", "outsider", None]:
        for v in [{**sb, "id": "abc"}, {**sb, "id": "-2"}, {k: x for k, x in sb.items() if k != "outcomesContextId"},
                  {k: x for k, x in sb.items() if k != "outcomesContextType"},
                  {"id": "abc", "outcomesContextId": str(s["course"])}, sb]:
            out.append(gql(f"search {json.dumps(v)}", search, v, who))
    crub = rs_doc(io, "DOC_COURSE_RUBRICS_PLAIN")
    srub = rs_doc(io, "DOC_SHARED_COURSE_RUBRIC_PLAIN")
    prof = rs_doc(io, "DOC_COURSE_PROFICIENCY_RATINGS_PLAIN")
    rprev = rs_doc(io, "DOC_RUBRIC_PREVIEW_PLAIN")
    c = str(s["course"])
    bad_ids = ["abc", relay("Account", s["root"]), relay("Course", c), "Q291cnNl", "!!", "-4", "999999"]
    for who in ["teacher", "s1", None]:
        for i in bad_ids:
            out.append(gql(f"crub {i}", crub, {"courseId": i}, who))
            out.append(gql(f"srub {i}", srub, {"courseId": i, "rubricId": str(s["rubric"])}, who))
            out.append(gql(f"prof {i}", prof, {"courseID": i}, who))
        out.append(gql("prof missing", prof, {}, who))
        for i in ["abc", relay("Course", c), relay("Rubric", s["rubric"]), "!!", "999999", str(s["rubric"])]:
            out.append(gql(f"rprev {i}", rprev, {"id": i}, who))
    addr = rs_doc(io, "DOC_ADDR_COMMON_NO_SIS_PLAIN")
    me = str(s["s1_id"])
    for v in [{}, {"userID": me}, {"courseContextCode": f"course_{c}"}, {"userID": "abc"},
              {"userID": "abc", "courseContextCode": f"course_{c}"}, {"userID": me, "courseContextCode": f"course_{c}"}]:
        out.append(gql(f"addr {json.dumps(v)}", addr, v))
    # dashboard
    instr = rs_doc(da, "DOC_COURSE_INSTRUCTORS_PLAIN")
    stats = rs_doc(da, "DOC_USER_COURSE_STATISTICS_PLAIN")
    widget = rs_doc(da, "DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_PLAIN")
    for who in ["s1", None]:
        out.append(gql("instr missing", instr, {}, who))
        out.append(gql("instr ok", instr, {"courseIds": [c]}, who))
        d = {"startDate": "2026-01-01T00:00:00Z", "endDate": "2026-12-01T00:00:00Z"}
        for v in [{"userId": me, "endDate": d["endDate"]}, {"userId": "abc", **d}, {"userId": "abc", "endDate": d["endDate"]},
                  {"userId": "abc", "startDate": "x", "endDate": d["endDate"]}, {"userId": "-1", **d}, {"userId": me, **d}]:
            out.append(gql(f"stats {json.dumps(v)}", stats, v, who))
        out.append(gql("widget missing", widget, {"filters": {}}, who, write=True))
    # discussions
    dq = json_doc("GetDiscussionQuery_plain")
    sq = json_doc("GetDiscussionSubentriesQuery_plain")
    t = str(s["topic"])
    for who in ["s1", "outsider", None]:
        for v in [{"perPage": 20}, {"discussionID": t}, {}, {"discussionID": t, "perPage": "x"}, {"discussionID": t, "perPage": 20}]:
            out.append(gql(f"disc {json.dumps(v)}", dq, v, who))
        for r in ["abc", "999999", f"0~{s['entry']}", ""]:
            out.append(gql(f"subent rel {r}", sq, {"discussionEntryID": str(s["entry"]), "relativeEntryId": r, "first": 5}, who))
    # grading
    lti = rs_doc(gr, "DOC_LTI_ASSET_REPORTS_FOR_STUDENT_PLAIN")
    rub = rs_doc(gr, "DOC_GET_RUBRIC_PLAIN")
    ags = rs_doc(gr, "DOC_ACCOUNT_GRADING_STATUS_PLAIN")
    sub = str(s["sub_open"])
    for who in ["s1", "teacher", "admin", None]:
        for i in ["abc", relay("Course", c), relay("Submission", sub), "!!", "999999"]:
            out.append(gql(f"ltirep {i}", lti, {"submissionId": i}, who))
        for i in ["abc", relay("Course", c), relay("Account", s["root"]), "!!", "999999", str(s["root"])]:
            out.append(gql(f"acctgs {i}", ags, {"accountId": i}, who))
        for a in ["abc", "-1", str(s["asg_open"])]:
            out.append(gql(f"getrubric asg {a}", rub, {"assignmentLid": a, "submissionID": sub, "courseID": c, "submissionAttempt": 1}, who))
    # CreateDiscussionEntry's subject (controller context): ids no row has
    ce = rs_doc("ops_wave7.rs", "DOC_CREATE_ENTRY_PLAIN")
    for who in ["s1", None]:
        for i in ["abc", "", None, "999999"]:
            out.append(gql(f"cde {i!r}", ce, {"discussionTopicId": i, "message": "hi"}, who, write=True))
    return out


SETS = {"graphql": graphql}


XHR = {"X-Requested-With": "XMLHttpRequest"}
FORM_H = {"X-Canvas-Test-Forgery": "0"}


def web(name, path, who, method="GET", accept=HTML, form=None, headers=None, write=None):
    h = dict(FORM_H)
    h.update(headers or {})
    w = (method != "GET") if write is None else write
    return Case(f"{method} {path} {name} {who}", path, who, method, accept, h, form=form, write=w, rows=ER_ROWS)


def courses(s):
    c, g = s["course"], s["group"]
    out = []
    for who in ["teacher", "s1", None]:
        for acc, hd in [(HTML, {}), ("application/json", {}), ("application/json", XHR)]:
            for m in [None, "put", "bogus", "post", "delete"]:
                for i in ["999999", "abc"]:
                    form = {"_method": m} if m else {}
                    out.append(web(f"_method={m} {acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/unenroll/{i}", who, "POST", acc, form, hd))
                    out.append(web(f"_method={m} {acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/conclude_user/{i}", who, "POST", acc, form, hd))
            out.append(web(f"hdr put {acc[:9]}", f"/courses/{c}/unenroll/999999", who, "POST", acc, {}, {**hd, "X-HTTP-Method-Override": "PUT"}))
            for m in [None, "put", "bogus"]:
                out.append(web(f"_method={m} {acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/test_student", who, "POST", acc, {"_method": m} if m else {}, hd))
            out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/statistics", who, accept=acc, headers=hd))
            out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/copy", who, accept=acc, headers=hd))
            out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/student_view", who, "POST", acc, {}, hd))
            out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/student_view", who, "DELETE", acc, None, hd))
            out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/groups/{g}/user_services", who, accept=acc, headers=hd))
            out.append(web(f"plain {acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/copy", who, "POST", acc, {"course[name]": "C"}, hd))
    out.append(web("outsider", f"/groups/{g}/user_services", "outsider"))
    out.append(web("outsider", f"/courses/{c}/statistics", "outsider"))
    for who in ["teacher", "admin"]:
        for acc, hd in [(HTML, {}), ("application/json", {}), ("application/json", XHR)]:
            for acct in ["abc", "999999", "", str(s["root"])]:
                out.append(web(f"acct={acct} {acc[:9]}{'xhr' if hd else ''}", f"/courses/{c}/copy", who, "POST", acc,
                               {"course[name]": "C", "course[account_id]": acct}, hd))
        for t in ["abc", " ", "", "999999"]:
            out.append(web(f"term={t!r}", f"/courses/{c}/copy", who, "POST", "application/json",
                           {"course[name]": "C", "course[term_id]": t, "course[enrollment_term_id]": "1"}))
    return out


SETS["courses"] = courses


def courses_writes(s):
    c = s["course"]
    out = []
    for who in ["teacher", "s1", None]:
        for acc, hd in [(HTML, {}), ("application/json", {}), ("application/json", XHR)]:
            t = f"{acc[:9]}{'xhr' if hd else ''}"
            out.append(web(f"name {t}", f"/courses/{c}", who, "PUT", acc, {"course[name]": "Renamed"}, hd))
            out.append(web(f"gps {t}", f"/courses/{c}", who, "PUT", acc, {"course[grade_passback_setting]": "nightly_sync"}, hd))
            out.append(web(f"avail {t}", f"/courses/{c}", who, "PUT", acc, {"course[start_at]": "2026-01-01"}, hd))
            out.append(web(f"for_reload {t}", f"/courses/{c}?for_reload=1", who, "PUT", acc, {"course[name]": "R"}, hd))
            for m in [None, "get", "bogus", "post"]:
                out.append(web(f"_method={m} {t}", f"/courses/{c}", who, "POST", acc, {"_method": m, "course[name]": "x"} if m else {"course[name]": "x"}, hd))
            for i in ["999999", "abc", str(c)]:
                out.append(web(f"destroy {i} {t}", f"/courses/{i}", who, "DELETE", acc, None, hd))
                out.append(web(f"destroy post {i} {t}", f"/courses/{i}", who, "POST", acc, {"_method": "delete"}, hd))
                out.append(web(f"reset {i} {t}", f"/courses/{i}/reset_content", who, "POST", acc, {}, hd))
    return out


SETS["courses_writes"] = courses_writes


def accounts(s):
    r = s["root"]
    out = []
    pages = ["admin_tools", "calendar_settings", "sub_accounts", "avatars", "statistics", "theme_editor",
             "reports_tab", "sis_import", "sis_import.json"]
    for who in ["admin", "teacher", "s1", None]:
        for p in pages:
            for acc, hd in [(HTML, {}), ("application/json", {}), ("application/json", XHR)]:
                out.append(web(f"{acc[:9]}{'xhr' if hd else ''}", f"/accounts/{r}/{p}", who, accept=acc, headers=hd))
    return out


SETS["accounts"] = accounts


def pages(s):
    """Pages whose handlers changed only on paths that can't run (templates,
    Target::existing, csp prefix): they must still match Rails."""
    c, g, a, t = s["course"], s["group"], s["asg_open"], s["topic"]
    out = []
    for who in ["teacher", "s1", "admin"]:
        for p in [f"/courses/{c}/assignments/{a}", f"/courses/{c}/assignments/{a}/edit",
                  f"/courses/{c}/assignments/{a}/peer_reviews", f"/courses/{c}/assignments/{s['asg_lock']}",
                  f"/courses/{c}/discussion_topics/{t}", f"/courses/{c}/discussion_topics/{t}/insights",
                  f"/groups/{g}/discussion_topics", f"/groups/{g}/discussion_topics/{s['grp_topic']}"]:
            out.append(web("page", p, who))
    return out


SETS["pages"] = pages


def accounts_misc(s):
    r = s["root"]
    out = []
    for who in ["admin", "teacher", None]:
        for pg in ["0", "-1", "abc", "", "2"]:
            out.append(web(f"page={pg}", f"/api/v1/accounts/{r}/reports/grade_export_csv?page={pg}", who, accept="application/json"))
        for u in ["sis_user_id:nope", "sis_user_id:", "999999", "abc", f"{s['outsider_id']}"]:
            out.append(web("remove_user", f"/api/v1/accounts/{r}/users/{u}", who, "DELETE", "application/json"))
        for acc, hd in [(HTML, {}), ("application/json", {}), ("application/json", XHR)]:
            t = f"{acc[:9]}{'xhr' if hd else ''}"
            out.append(web(f"bc create {t}", f"/accounts/{r}/brand_configs", who, "POST", acc,
                           {"brand_config[variables][ic-brand-primary]": "#123456"}, hd))
            out.append(web(f"bc session {t}", f"/accounts/{r}/brand_configs/save_to_user_session", who, "POST", acc,
                           {"brand_config_md5": ""}, hd))
            out.append(web(f"bc destroy {t}", f"/accounts/{r}/brand_configs", who, "DELETE", acc, None, hd))
            out.append(web(f"theme {t}", f"/accounts/{r}/theme_editor", who, accept=acc, headers=hd))
            out.append(web(f"brand_configs {t}", f"/accounts/{r}/brand_configs", who, accept=acc, headers=hd))
            for m in [None, "put", "bogus", "delete"]:
                out.append(web(f"_method={m} {t}", f"/accounts/{r}/account_users/999999", who, "POST", acc,
                               {"_method": m} if m else {}, hd))
    return out


SETS["accounts_misc"] = accounts_misc


def batch4(s):
    """Login, unauthorized, not-found, method-override and raised swaps."""
    c, r, a, t, g = s["course"], s["root"], s["asg_open"], s["topic"], s["group"]
    J = "application/json"
    out = []
    fmts = [(HTML, {}), (J, {}), (J, XHR)]
    for who in ["admin", "teacher", "s1", None]:
        for acc, hd in fmts:
            f = f"{acc[:9]}{'xhr' if hd else ''}"
            # LOGIN_REQUIRED / unauthorized_at pages
            for p in [f"/courses/{c}/notebook", f"/accounts/{r}/settings", f"/accounts/{r}/terms",
                      f"/courses/{c}/youtube_migration", f"/accounts/{r}/grading_settings",
                      f"/courses/{c}/grading_standards", f"/courses/{c}/gradebook/blank_submission",
                      f"/accounts/{r}/authentication_providers", f"/accounts/{r}/test_ldap_connections",
                      f"/accounts/{r}/test_ldap_binds", f"/accounts/{r}/test_ldap_searches", f"/accounts/{r}/test_ldap_logins",
                      f"/courses/{c}/announcements/{s['topic_ann']}", f"/courses/{c}/assignments/{a}/rubric",
                      f"/courses/{c}/assignments/999999/rubric", f"/courses/{c}/users/{s['s1_id']}/usage",
                      f"/courses/{c}/users/abc/usage", f"/courses/{c}/users/{s['s1_id']}/usage?page=0",
                      f"/courses/{c}/users/{s['s1_id']}/usage?page=abc",
                      f"/courses/{c}/gradebook/change_gradebook_version?version=gradebook"]:
                out.append(web(f, p, who, accept=acc, headers=hd))
            out.append(web(f, "/dashboard/view", who, "PUT", acc, {"dashboard_view": "cards"}, hd))
            out.append(web(f, f"/courses/{c}/self_unenrollment/{s['e_s1_uuid']}", who, "POST", acc, {}, hd))
            out.append(web(f, f"/courses/999999/self_unenrollment/x", who, "POST", acc, {}, hd))
            out.append(web(f, f"/courses/999999/self_enrollment/x", who, accept=acc, headers=hd))
            out.append(web(f, f"/courses/abc/self_enrollment/x", who, accept=acc, headers=hd))
            out.append(web(f, f"/courses/{c}/limit_user_grading/abc", who, "POST", acc, {"limit": "1"}, hd))
            out.append(web(f, f"/courses/{c}/limit_user_grading/999999", who, "POST", acc, {"limit": "1"}, hd))
            out.append(web(f, f"/accounts/{r}", who, "PUT", acc, {"account[name]": "Root X"}, hd))
            out.append(web(f, f"/courses/{c}/assignments/{a}/assign_peer_reviews", who, "POST", acc, {}, hd))
            out.append(web(f, f"/courses/{c}/assignments/{a}/assign_peer_review", who, "POST", acc, {"reviewer_id": str(s["s1_id"]), "reviewee_id": str(s["s2_id"])}, hd))
            out.append(web(f, f"/accounts/{r}/account_notifications", who, "POST", acc,
                           {"account_notification[subject]": "S", "account_notification[message]": "M",
                            "account_notification[start_at]": "2026-01-01", "account_notification[end_at]": "2027-01-01"}, hd))
            for i in ["abc", "999999"]:
                out.append(web(f"{i} {f}", f"/accounts/{r}/account_notifications/{i}", who, "PUT", acc, {"account_notification[subject]": "S"}, hd))
                out.append(web(f"{i} {f}", f"/accounts/{r}/account_notifications/{i}", who, "DELETE", acc, None, hd))
            for m in ([None, "bogus"] if not hd else []):
                fm = {"_method": m} if m else {}
                for p in [f"/accounts/{r}/account_notifications/999999", f"/accounts/{r}", f"/logout",
                          f"/accounts/{r}/authentication_providers/999999", f"/accounts/{r}/authentication_providers/999999/debugging",
                          f"/accounts/{r}/sso_settings", f"/courses/{c}/assignments/{a}/peer_reviews/999999",
                          f"/courses/{c}/sections/999999", f"/accounts/{r}/terms/999999"]:
                    out.append(web(f"_method={m} {f}", p, who, "POST", acc, fm, hd))
    for who in ["teacher", "s1", None]:
        for m in [None, "bogus"]:
            fm = {"_method": m} if m else {}
            for p in [f"/api/v1/courses/{c}/assignments/{a}", f"/api/v1/courses/{c}/assignments/{a}/overrides/999999",
                      f"/api/v1/users/self/tokens/999999", f"/api/v1/courses/{c}/settings",
                      f"/api/v1/courses/{c}/discussion_topics/{t}", f"/api/v1/courses/{c}/enrollments/999999",
                      f"/api/v1/courses/{c}/enrollments/999999/reactivate",
                      f"/api/v1/courses/{c}/custom_gradebook_columns/999999",
                      f"/api/v1/courses/{c}/gradebook_settings", f"/api/v1/courses/{c}/gradebook_filters/999999",
                      f"/api/v1/courses/{c}/late_policy"]:
                out.append(web(f"_method={m}", p, who, "POST", J, fm))
        # raised before a write: missing params
        out.append(web("no order", f"/courses/{c}/assignment_groups/reorder", who, "POST", J, {}))
        out.append(web("empty order", f"/courses/{c}/assignment_groups/reorder", who, "POST", J, {"order": ""}))
        out.append(web("no assets", f"/courses/{c}/locks", who, accept=J))
        out.append(web("no assets html", f"/courses/{c}/locks", who))
        out.append(web("no token", "/api/v1/users/self/communication_channels/push", who, "DELETE", J, None))
        out.append(web("no _action", f"/api/v1/courses/{c}/discussion_topics/{t}/summaries/{s['summary']}/feedback", who, "POST", J, {}))
        out.append(web("no column_order", f"/courses/{c}/gradebook/save_gradebook_column_order", who, "POST", J, {}))
        out.append(web("str column_order", f"/courses/{c}/gradebook/save_gradebook_column_order", who, "POST", J, {"column_order": "x"}))
        out.append(web("no positions", f"/api/v1/users/self/dashboard_positions", who, "PUT", J, {}))
        out.append(web("bad tab", f"/api/v1/courses/{c}/tabs/nope", who, "PUT", J, {"position": "2"}))
        for u in ["", "abc", "999999", "self"]:
            out.append(web(f"cc index {u!r}", f"/communication_channels?user_id={u}" if u else "/communication_channels", who))
            out.append(web(f"cc index {u!r} json", f"/communication_channels?user_id={u}", who, accept=J))
        out.append(web("ignore missing", "/api/v1/users/self/todo/assignment_999999/submitting", who, "DELETE", J, None))
    return out


SETS["batch4"] = batch4
