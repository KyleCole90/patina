"""w32 graphql-public: every Course field for viewers outside the course.

Anonymous (persisted-query flag on, outside the app) and signed-in
non-member viewers of a public course (`is_public`) and of one public to
signed-in users (`is_public_to_auth_users`). Seed: w30 seed plus
w31/seed_b.rb (set C).
"""
exec(open(__file__.replace("w32/public.py", "w31/b_common.py")).read())
C = S["course"]
FLAG = ("INSERT INTO feature_flags (context_type, context_id, feature, state, created_at, updated_at) "
        "VALUES ('Account', 1, 'graphql_persisted_queries', 'on', now(), now());")
VIS = {
    "public": f"UPDATE courses SET is_public = true WHERE id = {C};",
    "auth": f"UPDATE courses SET settings = E'---\\n:is_public_to_auth_users: true\\n' WHERE id = {C};",
}
pq = "GetModulesStudentQuery"
CASES = []
FIELDS = [
    "account { _id name }", "activityStream { summary { type count } }", "allowFinalGradeOverride",
    "applyGroupWeights", "assignmentGroups { _id name }", "assignmentGroupsConnection { nodes { _id name } }",
    "assignmentPostPolicies { nodes { _id } }", "assignmentsConnection { nodes { _id name } }",
    "availableModerators { nodes { _id } }", "availableModeratorsCount", "careerLearningLibraryOnly",
    "courseNickname", "createdAt", "customGradeStatusesConnection { nodes { _id } }",
    "dashboardCard { shortName }", "discussionsConnection { nodes { _id title } }",
    "enrollmentsConnection { nodes { _id } }", "externalToolsConnection { nodes { _id } }",
    "filesConnection { nodes { _id displayName } }", "foldersConnection { nodes { _id name } }", "gradeStatuses",
    "gradingPeriodsConnection { nodes { _id } }", "gradingStandard { _id title }", "groupSets { _id name }",
    "groupSetsConnection { nodes { _id } }", "groupsConnection { nodes { _id name } }", "horizonCourse",
    "imageUrl", "moduleProgressionStatistics { __typename }", "modulesConnection { nodes { _id name } }",
    "outcomeAlignmentStats { totalOutcomes }", "outcomeCalculationMethod { _id }", "outcomeProficiency { _id }",
    "pagesConnection { nodes { _id title } }", "permissions { manageGrades }", "postPolicy { _id }",
    "quizzesConnection { nodes { _id title } }", "relevantGradingPeriodGroup { _id }",
    "rootOutcomeGroup { _id title }", "rubricsConnection { nodes { _id } }",
    "sectionsConnection { nodes { _id name } }", "settings { allowStudentForumAttachments }", "sisId",
    "submissionStatistics { submissionsDueThisWeekCount }", "submissionsConnection { nodes { _id } }",
    "syllabusBody", "term { _id name }", "updatedAt", "usersConnection { nodes { _id name } }",
    "usersConnectionCount",
]
fname = lambda f: f.split(" ")[0]
for vis in ("public", "auth"):
    for f in FIELDS:
        doc = f'{{ course(id: "{C}") {{ _id {f} }} }}'
        if vis == "public":
            CASES.append((f"anon-{vis}-{fname(f)}", {"operationName": pq, "query": doc, "variables": {"courseId": str(C)}},
                          {}, None, "w", FLAG + VIS[vis]))
        CASES.append((f"outsider-{vis}-{fname(f)}", doc, {}, S["outsider_pid"], "w", VIS[vis]))

# shapes: edges, pageInfo, paging, nested node fields, several fields at once
SYL = f"UPDATE courses SET syllabus_body = '<p>w32 syllabus</p>' WHERE id = {C};"
UNPUB = f"UPDATE context_modules SET workflow_state = 'unpublished' WHERE context_id = {C};"
SHAPES = [
    ("syllabus", "syllabusBody", SYL),
    ("modules-edges", "modulesConnection { __typename edges { __typename cursor node { __typename _id id name position published } } pageInfo { hasNextPage hasPreviousPage startCursor endCursor } }", ""),
    ("modules-unpublished", "modulesConnection { nodes { _id name } }", UNPUB),
    ("groups-first", "assignmentGroupsConnection(first: 1) { nodes { _id name position groupWeight state } pageInfo { hasNextPage endCursor } }", ""),
    ("groups-after", 'assignmentGroupsConnection(first: 1, after: "MQ") { nodes { _id } pageInfo { hasPreviousPage } }', ""),
    ("groups-rules", "assignmentGroups { _id rules { dropLowest dropHighest } }", ""),
    ("term-fields", "term { _id id name startAt endAt sisTermId __typename }", ""),
    ("account-fields", "account { __typename id _id name workflowState }", ""),
    ("standard", "gradingStandard { __typename title }", ""),
    ("rubrics", "rubricsConnection { edges { node { _id title pointsPossible } } }", ""),
    ("statuses", "customGradeStatusesConnection { nodes { _id name color } }", ""),
    ("permissions-all", "permissions { manageGrades sendMessages viewAllGrades viewAnalytics becomeUser __typename }", ""),
    ("statistics-all", "submissionStatistics { __typename submissionsDueThisWeekCount missingSubmissionsCount submittedSubmissionsCount submissionsDueCount }", ""),
    ("outcome-group", "rootOutcomeGroup { _id title description contextType contextId }", ""),
    ("proficiency", "outcomeProficiency { _id contextType contextId }", ""),
    ("many", "name createdAt sectionsConnection { nodes { name } } modulesConnection { nodes { name } } term { name } postPolicy { _id } usersConnection { nodes { _id } } gradeStatuses", ""),
    ("many-raise", "name modulesConnection { nodes { name } } pagesConnection { nodes { _id } }", ""),
]
for vis in ("public", "auth"):
    for label, f, extra in SHAPES:
        doc = f'{{ course(id: "{C}") {{ _id {f} }} }}'
        if vis == "public":
            CASES.append((f"anon-{vis}-{label}", {"operationName": pq, "query": doc, "variables": {"courseId": str(C)}},
                          {}, None, "w", FLAG + VIS[vis] + extra))
        CASES.append((f"outsider-{vis}-{label}", doc, {}, S["outsider_pid"], "w", VIS[vis] + extra))
# the course isn't public: null for both, whatever the selection
for label, f, extra in SHAPES[:3]:
    doc = f'{{ course(id: "{C}") {{ _id {f} }} }}'
    CASES.append((f"anon-private-{label}", {"operationName": pq, "query": doc, "variables": {"courseId": str(C)}},
                  {}, None, "w", FLAG + extra))
    CASES.append((f"outsider-private-{label}", doc, {}, S["outsider_pid"], "w", extra))
# members still get their own answers
for who in ("student", "teacher"):
    for label, f, extra in SHAPES[:3]:
        doc = f'{{ course(id: "{C}") {{ _id {f} }} }}'
        CASES.append((f"{who}-{label}", doc, {}, S[f"{who}_pid"], "w", extra))
# variables and legacyNode roots
CASES.append(("anon-public-legacy", {"operationName": pq, "query": 'query GetModulesStudentQuery($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id modulesConnection(first: 5) { nodes { _id name } } syllabusBody } } }', "variables": {"courseId": str(C)}}, {}, None, "w", FLAG + VIS["public"] + SYL))
CASES.append(("outsider-auth-legacy", 'query Q($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id modulesConnection { nodes { _id name } } syllabusBody } } }', {"courseId": str(C)}, S["outsider_pid"], "w", VIS["auth"] + SYL))

# content: a wiki with a published and an unpublished page, two quizzes,
# and the student's module progression
CONTENT = (
    "INSERT INTO wikis (id, title, created_at, updated_at, root_account_id) VALUES (900, 'w32 wiki', now(), now(), 1);"
    f"UPDATE courses SET wiki_id = 900 WHERE id = {C};"
    "INSERT INTO wiki_pages (wiki_id, title, url, workflow_state, created_at, updated_at, context_type, context_id, root_account_id) VALUES"
    f" (900, 'w32 page b', 'w32-page-b', 'active', now(), now(), 'Course', {C}, 1),"
    f" (900, 'w32 page a', 'w32-page-a', 'unpublished', now(), now(), 'Course', {C}, 1);"
    "INSERT INTO quizzes (title, context_type, context_id, workflow_state, points_possible, created_at, updated_at, root_account_id) VALUES"
    f" ('w32 quiz', 'Course', {C}, 'available', 5, now(), now(), 1), ('w32 draft quiz', 'Course', {C}, 'unpublished', 1, now(), now(), 1);"
    f"INSERT INTO context_module_progressions (context_module_id, user_id, workflow_state, current, created_at, updated_at, root_account_id) VALUES ({S['module']}, {S['student_id']}, 'started', true, now(), now(), 1);"
)
LISTS = [
    ("pages", "pagesConnection { nodes { _id title published } }"),
    ("quizzes", "quizzesConnection { nodes { _id title pointsPossible published } }"),
    ("discussions", "discussionsConnection(first: 3) { nodes { _id title published } pageInfo { hasNextPage } }"),
    ("assignments", "assignmentsConnection { edges { cursor node { _id name pointsPossible published } } }"),
    ("progression", "moduleProgressionStatistics { completedModulesCount totalModulesCount inProgressModulesCount lockedModulesCount }"),
    ("nickname", "courseNickname"),
]
for label, f in LISTS:
    doc = f'{{ course(id: "{C}") {{ _id {f} }} }}'
    for who in ("outsider", "student", "teacher"):
        CASES.append((f"{who}-public-{label}-content", doc, {}, S[f"{who}_pid"], "w", VIS["public"] + CONTENT))
    CASES.append((f"anon-public-{label}-content", {"operationName": pq, "query": doc, "variables": {"courseId": str(C)}},
                  {}, None, "w", FLAG + VIS["public"] + CONTENT))
CASES.append(("outsider-public-files-relay", f'{{ course(id: "{rel("Course", C)}") {{ filesConnection {{ nodes {{ _id }} }} }} }}', {}, S["outsider_pid"], "w", VIS["public"]))
