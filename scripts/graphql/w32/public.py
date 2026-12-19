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
# Rails reads enrollments and submissions unordered: give write cases one heap layout
CLUSTER = ["enrollments", "submissions"]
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

# w32 graphql-course-fields: every Course field for every role in the course
DESIGNER = (f"INSERT INTO enrollments (user_id, course_id, type, role_id, workflow_state, course_section_id, root_account_id,"
            f" created_at, updated_at) VALUES ({S['outsider_pid']}, {C}, 'DesignerEnrollment', 6, 'active', {S['section']}, 1, now(), now());"
            "INSERT INTO enrollment_states (enrollment_id, state, state_is_current, access_is_current, lock_version, updated_at,"
            " root_account_id) SELECT id, 'active', true, true, 1, now(), 1 FROM enrollments WHERE type = 'DesignerEnrollment';")
MEMBERS = [("teacher", S["teacher_pid"], ""), ("ta", S["ta_pid"], ""), ("student", S["student_pid"], ""),
           ("observer", S["observer_pid"], ""), ("designer", S["outsider_pid"], DESIGNER), ("admin", S["admin_pid"], "")]
for who, pid, extra in MEMBERS:
    for f in FIELDS:
        CASES.append((f"role-{who}-{fname(f)}", f'{{ course(id: "{C}") {{ _id {f} }} }}', {}, pid, "w", extra))

# rights holders' content: files, an uploaded course image, a course with no
# root outcome group, a grading period group, inherited settings, and fuller
# selections of the fields a role's right opens
FILES = ("INSERT INTO attachments (id, context_type, context_id, display_name, filename, content_type, file_state, workflow_state,"
         " uuid, root_account_id, created_at, updated_at, size) VALUES"
         f" (900, 'Course', {C}, 'w32 b.png', 'b.png', 'image/png', 'available', 'processed', 'w32uuidb', 1, now(), now(), 10),"
         f" (901, 'Course', {C}, 'w32 a.txt', 'a.txt', 'text/plain', 'available', 'processed', 'w32uuida', 1, now(), now(), 10),"
         f" (902, 'Course', {C}, 'w32 gone.txt', 'gone.txt', 'text/plain', 'deleted', 'processed', 'w32uuidc', 1, now(), now(), 10);")
IMAGE = FILES + f"UPDATE courses SET settings = E'---\\n:image_id: \\'900\\'\\n' WHERE id = {C};"
NOROOT = f"UPDATE learning_outcome_groups SET workflow_state = 'deleted' WHERE context_type = 'Course' AND context_id = {C};"
GPG = ("INSERT INTO grading_period_groups (title, course_id, workflow_state, weighted, display_totals_for_all_grading_periods,"
       f" created_at, updated_at, root_account_id) VALUES ('w32 periods', {C}, 'active', true, false, now(), now(), 1);")
INHERIT = ("UPDATE accounts SET settings = E'---\\n:lock_all_announcements:\\n  :value: true\\n  :locked: true\\n"
           ":usage_rights_required:\\n  :value: true\\n  :locked: false\\n:restrict_student_past_view:\\n  :value: true\\n"
           ":enable_as_k5_account:\\n  :value: true\\n' WHERE id = 1;"
           f"UPDATE courses SET settings = E'---\\n:usage_rights_required: false\\n:alt_name: w32 friendly\\n"
           f":restrict_quantitative_data: \\'false\\'\\n:show_student_only_module_id: 1\\n:hide_final_grade: true\\n"
           f":course_color: \\'#ff0000\\'\\n:image_url: http://example.com/x.png\\n' WHERE id = {C};")
SETTINGS_ALL = ("settings { __typename allowFinalGradeOverride allowStudentDiscussionTopics allowStudentForumAttachments"
                " allowStudentDiscussionEditing allowStudentDiscussionReporting allowStudentAnonymousDiscussionTopics"
                " filterSpeedGraderByStudentGroup gradingStandardEnabled gradingStandardId gradePassbackSetting"
                " allowStudentOrganizedGroups hideFinalGrades hideDistributionGraphs hideSectionsOnCourseUsersPage"
                " lockAllAnnouncements usageRightsRequired restrictStudentPastView restrictStudentFutureView"
                " restrictQuantitativeData showAnnouncementsOnHomePage homePageAnnouncementLimit syllabusCourseSummary"
                " homeroomCourse imageUrl imageId bannerImageUrl bannerImageId courseColor friendlyName defaultDueTime"
                " conditionalRelease showTeacherOnlyModuleId showStudentOnlyModuleId }")
CARD_ALL = "dashboardCard { __typename shortName originalName longName courseCode assetString href isHomeroom published isFavorited }"
RICH = [
    ("files", "filesConnection { nodes { _id id displayName __typename } pageInfo { hasNextPage } }", FILES),
    ("files-first", "filesConnection(first: 1) { edges { cursor node { _id displayName } } }", FILES),
    ("image", "imageUrl", IMAGE),
    ("noroot", "rootOutcomeGroup { _id title contextType contextId }", NOROOT),
    ("gpg", "relevantGradingPeriodGroup { __typename _id id title weighted displayTotals }", GPG),
    ("settings-all", SETTINGS_ALL, ""),
    ("settings-inherit", SETTINGS_ALL, INHERIT),
    ("card-all", CARD_ALL, ""),
    ("card-k5", CARD_ALL, INHERIT + "INSERT INTO favorites (user_id, context_type, context_id, created_at, updated_at, root_account_id)"
     " SELECT id, 'Course', 1, now(), now(), 1 FROM users ON CONFLICT DO NOTHING;"),
    ("postpolicy", "postPolicy { __typename _id id postManually } assignmentPostPolicies(first: 2) { edges { cursor node { _id postManually } } pageInfo { hasNextPage endCursor } }", ""),
    ("roster", "enrollmentsConnection { nodes { _id type state } } usersConnection(first: 2, after: \"MQ\") { nodes { _id name } pageInfo { hasPreviousPage } } usersConnectionCount", ""),
    ("moderators", "availableModerators { edges { node { _id name } } } availableModeratorsCount", ""),
    ("groups", "groupsConnection { nodes { __typename _id name } } groupSets { _id name } groupSetsConnection { nodes { _id name } }", ""),
    ("stream", "activityStream { __typename summary { __typename type count unreadCount notificationCategory } }", ""),
    ("stats", "submissionStatistics { __typename missingSubmissionsCount submissionsDueThisWeekCount }", ""),
    ("alignment", "outcomeAlignmentStats { __typename totalOutcomes alignedOutcomes totalAlignments totalArtifacts alignedArtifacts artifactAlignments }",
     "INSERT INTO feature_flags (context_type, context_id, feature, state, created_at, updated_at) VALUES ('Account', 1, 'improved_outcomes_management', 'on', now(), now());"),
    ("submissions", "submissionsConnection { nodes { _id } pageInfo { hasNextPage } }", ""),
]
for who, pid, extra in MEMBERS + [("outsider", S["outsider_pid"], VIS["public"])]:
    for label, f, pre in RICH:
        CASES.append((f"rich-{who}-{label}", f'{{ course(id: "{C}") {{ _id {f} }} }}', {}, pid, "w", extra + pre))
CASES.append(("rich-anon-image", {"operationName": pq, "query": f'{{ course(id: "{C}") {{ _id imageUrl }} }}', "variables": {"courseId": str(C)}},
              {}, None, "w", FLAG + VIS["public"] + IMAGE))
CASES.append(("rich-anon-noroot", {"operationName": pq, "query": f'{{ course(id: "{C}") {{ _id rootOutcomeGroup {{ _id title }} }} }}', "variables": {"courseId": str(C)}},
              {}, None, "w", FLAG + VIS["public"] + NOROOT))

# list arguments: enrollment and submission filters
FILTERS = [
    ("enr-states", "enrollmentsConnection(filter: {states: [active, deleted]}) { nodes { _id state } }",
     f"UPDATE enrollments SET workflow_state = 'deleted' WHERE id = 3;"),
    ("enr-types", "enrollmentsConnection(filter: {types: StudentEnrollment}) { nodes { _id type } }", ""),
    ("enr-users", f'enrollmentsConnection(filter: {{userIds: ["{rel("User", S["student_id"])}", "{S["ta_id"]}"]}}) {{ nodes {{ _id }} }}', ""),
    ("enr-associated", f'enrollmentsConnection(filter: {{associatedUserIds: ["{S["student_id"]}"], states: []}}) {{ nodes {{ _id type }} }}', ""),
    ("enr-null", "enrollmentsConnection(filter: null) { nodes { _id } }", ""),
    ("sub-states", "submissionsConnection(filter: {states: [unsubmitted, graded]}) { nodes { _id } }", ""),
    ("sub-students", f'submissionsConnection(studentIds: ["{S["student2_id"]}", "{S["student_id"]}"]) {{ nodes {{ _id }} }}', ""),
    ("sub-students-empty", "submissionsConnection(studentIds: [], filter: {}) { nodes { _id } }", ""),
]
for who, pid, extra in MEMBERS[:3] + [("outsider", S["outsider_pid"], VIS["public"])]:
    for label, f, pre in FILTERS:
        CASES.append((f"filter-{who}-{label}", f'{{ course(id: "{C}") {{ _id {f} }} }}', {}, pid, "w", extra + pre))
CASES.append(("filter-teacher-enr-var", 'query Q($f: EnrollmentFilterInput) { course(id: "1") { enrollmentsConnection(filter: $f) { nodes { _id type } } } }',
              {"f": {"types": ["TeacherEnrollment", "TaEnrollment"]}}, S["teacher_pid"], "w", ""))
