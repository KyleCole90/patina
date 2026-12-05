# ids-a group D: graphql, lti, inbox, groups_collab, pages. Odd id forms on
# each route whose id fallback was removed. Executed by cases.py (Case, SETS,
# HTML, odd_forms, cases). GraphQL documents are read from the Rust source
# (run.sh runs from the checkout root), so the requests match a known one.
import base64, glob, json, os, re

_GQL_DIR = "rust/crates/web/src/routes/graphql"


def _doc(op):
    """The first (plain) known document for operation `op`."""
    pat = re.compile(r"query\s+" + re.escape(op) + r"\b")
    for f in sorted(glob.glob(os.path.join(_GQL_DIR, "**", "*.graphql"), recursive=True)):
        text = open(f).read()
        if pat.search(text):
            return text
    for f in sorted(glob.glob(os.path.join(_GQL_DIR, "*.rs"))):
        for m in re.finditer(r'r#"(.*?)"#', open(f).read(), re.S):
            if pat.search(m.group(1)) and "__typename" not in m.group(1):
                return m.group(1)
    raise KeyError(op)


def _relay(ty, id_):
    return base64.b64encode(f"{ty}-{id_}".encode()).decode()


# What `find`, `where(id:)`, IDLoader and `id.to_s ==` read differently
def gql_forms(n):
    return [f"{n}abc", f"0~{n}", f"1~{n}", str(10**13 + n), "abc", "-1", f" {n}", f"0{n}", f"{n}\n"]


def gql(name, op, variables, whos):
    doc = _doc(op)
    return [Case(f"gql {name} {w}", "/api/graphql", w, "POST",
                 json_body={"operationName": op, "query": doc, "variables": variables})
            for w in whos]


FAV_ROWS = lambda s: f"SELECT id, settings FROM accounts WHERE id = {s['root']}"


def group_d(s):
    c, g, root = s["course"], s["group"], s["root"]
    s1, t, sub, asg = s["s1_id"], s["teacher_id"], s["sub"], s["asg_open"]
    U = ["s1", "teacher", None]
    out = []

    # legacyNode(type: User) roots: IDLoader keys (`0~n`, `0n`, `n\n` load
    # the user; `1~n`, `-1`, `abc` are null; `nabc`, ` n` are Rails' KeyError)
    user_ops = [
        ("GetUserGroups", "userID", {}),
        ("GetUserEnrollments", "userId", {}),
        ("GetUserInboxLabels", "userID", {}),
        ("GetUserCourses", "userID", {}),
        ("GetTotalRecipients", "userID", {}),
        ("GetConversationsQuery", "userID", {"filter": [], "scope": ""}),
        ("GetUserConversations", "userId", {"first": 5}),
        ("GetUserAnnouncements", "userId", {"first": 5}),
        ("GetUserCourseWork", "userId", {"first": 5}),
        ("GetRecentGrades", "userId", {"first": 5}),
        ("GetInboxAddressBookRecipients", "userID", {"courseContextCode": f"course_{c}", "context": f"course_{c}"}),
    ]
    for op, var, extra in user_ops:
        for f in gql_forms(s1):
            out += gql(f"{op} {f!r}", op, {var: f, **extra}, U)
    for f in gql_forms(s1) + ["", " "]:
        out += gql(f"GetRecentGrades observed {f!r}", "GetRecentGrades", {"userId": str(s1), "first": 5, "observedUserId": f}, ["s1"])

    # GetAssignments: legacyNode(Course), User.find(studentId), where(grading_period_id:)
    for f in gql_forms(c):
        out += gql(f"GetAssignments course {f!r}", "GetAssignments", {"courseID": f, "studentId": str(s1)}, U)
    for f in gql_forms(s1):
        out += gql(f"GetAssignments student {f!r}", "GetAssignments", {"courseID": str(c), "studentId": f}, ["s1", "s2", "outsider"])
    for f in ["5abc", "0~5", "abc", "-1", "99999999999999999999"]:
        out += gql(f"GetAssignments gp {f!r}", "GetAssignments", {"courseID": str(c), "studentId": str(s1), "gradingPeriodID": f}, ["s1"])

    # GetProgressOverview: courses(ids:) prepare, then observedUserId `to_s ==`
    for f in gql_forms(c) + [_relay("Course", c), _relay("Assignment", c), "99999999999999999999"]:
        out += gql(f"GetProgressOverview ids {f!r}", "GetProgressOverview", {"courseIds": [f]}, ["s1", "outsider"])
    out += gql("GetProgressOverview mixed", "GetProgressOverview", {"courseIds": [str(c), f" {c}"]}, ["s1"])
    for f in gql_forms(s1):
        out += gql(f"GetProgressOverview observed {f!r}", "GetProgressOverview", {"courseIds": [str(c)], "observedUserId": f}, ["s1"])

    # course(id:) and assignment(id:): legacy `\A\d+\Z`, else a relay id whose id goes to IDLoader
    for f in gql_forms(c):
        out += gql(f"GetCourseAlignmentStats raw {f!r}", "GetCourseAlignmentStatsQuery", {"id": f}, ["teacher", "s1"])
        out += gql(f"GetCourseAlignmentStats relay {f!r}", "GetCourseAlignmentStatsQuery", {"id": _relay("Course", f)}, ["teacher"])
    for f in gql_forms(asg) + [_relay("Assignment", f"0~{asg}"), _relay("Assignment", f"1~{asg}")]:
        out += gql(f"GetStudentAssignment {f!r}", "GetStudentAssignment", {"assignmentLid": f, "submissionID": _relay("Submission", sub)}, ["s1"])

    # legacyNode(type: Course | LearningOutcomeGroup | Submission)
    for f in gql_forms(c):
        out += gql(f"GetExternalToolsQuery {f!r}", "GetExternalToolsQuery", {"courseId": f}, ["teacher", "outsider"])
        out += gql(f"SearchOutcomeAlignments {f!r}", "SearchOutcomeAlignmentsQuery",
                   {"id": f, "outcomesContextId": str(c), "outcomesContextType": "Course"}, ["teacher"])
    for f in gql_forms(sub):
        out += gql(f"GetInboxSubmissionComments {f!r}", "GetInboxSubmissionComments", {"submissionID": f, "sort": "desc"}, ["s1", "outsider"])

    # group pages: api_find(Group.active) after require_user
    gforms = odd_forms(g) + ["sis_group_id:SL-G", f"0{g}"]
    G = ["teacher", "s1", None]
    for path in ["/groups/{X}/pages", "/groups/{X}/pages/front-page", "/groups/{X}/pages/front-page/edit",
                 "/groups/{X}/pages/front-page/revisions", "/groups/{X}/wiki", "/groups/{X}/new_page", "/groups/{X}/users"]:
        out += cases(f"group html {path}", path, gforms, G, accept=HTML)
    out += cases("course group show ctx", f"/courses/{{X}}/groups/{g}", odd_forms(c) + ["sis_course_id:SL-C"], G, accept=HTML)
    out += cases("course group show id", f"/courses/{c}/groups/{{X}}", gforms, G, accept=HTML)
    out += cases("account group show ctx", f"/accounts/{{X}}/groups/{s['acct_group']}", odd_forms(root) + ["self"], ["admin", "s1"], accept=HTML)

    # lti finished: api_find(Course.active | Account.active | Group.active)
    out += cases("finished course", "/courses/{X}/external_tools/1/finished", odd_forms(c) + ["sis_course_id:SL-C"], G, accept=HTML)
    out += cases("finished group", "/groups/{X}/external_tools/1/finished", gforms, G, accept=HTML)
    out += cases("finished account", "/accounts/{X}/external_tools/1/finished", odd_forms(root) + ["self"], ["admin", "s1"], accept=HTML)

    # top nav favorites: `Shard.global_id_for(params[:id])` (a write)
    for f in ["5abc", "0~5", "1~5", "abc", "-1", "99999999999999999999"]:
        for who in ["admin", "s1"]:
            out.append(Case(f"top nav fav del {f} {who}", f"/api/v1/accounts/{root}/external_tools/top_nav_favorites/{f}",
                            who, "DELETE", write=True, rows=FAV_ROWS))

    # inbox: api_find(User, user_id); other-shard filter ids match nothing
    out += cases("recipients user_id", "/api/v1/search/recipients?user_id={X}",
                 odd_forms(t) + ["self", "", "sis_user_id:SL-T", f"uuid:{s['s1_uuid']}"], ["s1", None])
    for f in [f"course_{10**13 + c}", f"user_{10**13 + t}", f"group_{10**13 + g}", f"section_{10**13 + 1}", f"course_{c}"]:
        out += cases(f"conversations filter {f}", "/api/v1/conversations?filter[]={X}", [f], ["s1", "teacher"])

    # wiki pages API: api_find(Course.active | Group.active), where.not(id: current_page_id)
    out += cases("api course pages", "/api/v1/courses/{X}/pages", odd_forms(c) + ["sis_course_id:SL-C"], ["teacher", "s1", None])
    out += cases("api group pages", "/api/v1/groups/{X}/pages", gforms, ["teacher", "s1", None])
    out += cases("title availability", f"/api/v1/courses/{c}/page_title_availability?title=Front&current_page_id={{X}}",
                 ["5abc", "abc", "-1", "0~5", "99999999999999999999", "%20"], ["teacher"])
    return out


SETS["D"] = group_d
