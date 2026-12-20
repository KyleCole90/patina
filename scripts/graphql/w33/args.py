"""Course list arguments against the w30 plus w31 seed_b snapshot."""
exec(open(__file__.replace("w33/args.py", "w31/b_common.py")).read())
CASES = []
C = S["course"]
student = S["student_id"]


def course(label, fields, pid=T):
    CASES.append((label, f'{{ course(id: "{C}") {{ {fields} }} }}', {}, pid, "w"))


def connection(label, name, args, pid=T):
    field = f'{name}({args}) {{ nodes {{ _id }} pageInfo {{ hasNextPage }} }}'
    if name == "usersConnection":
        field += f' usersConnectionCount({args})'
    course(label, field, pid)


for key, value in [
    ("enrollmentStates", "[active, completed]"), ("enrollmentStates", "inactive"),
    ("enrollmentTypes", "TeacherEnrollment"), ("enrollmentRoleIds", '["999999"]'),
    ("searchTerm", '"student"'), ("searchTerm", '"x"'), ("excludeTestStudents", "true"),
    ("userIds", f'["{rel("User", student)}"]'), ("userIds", "[]"),
]:
    connection(f"users-{key}-{len(CASES)}", "usersConnection", f"filter: {{{key}: {value}}}")
for key in ["name", "sis_id", "login_id", "total_activity_time", "last_activity_at", "section_name", "role"]:
    connection(f"sort-{key}", "usersConnection", f"sort: {{field: {key}, direction: desc}}")
for label, pid in ROLES[:-1]:
    connection(f"ids-{label}", "usersConnection", f'userIds: ["{student}"]', pid)
    course(f"groups-{label}", """groupSets(includeNonCollaborative:true) { _id }
      groupSetsConnection(includeNonCollaborative:true) { nodes { _id } }
      groupsConnection(includeNonCollaborative:true) { nodes { _id } }""", pid)
    course(f"statistics-{label}", """submissionStatistics {
      missingSubmissionsCount all:missingSubmissionsCount(onlyCurrentGradingPeriod:false)
      submissionsDueThisWeekCount submittedSubmissionsCount submissionsDueCount
      submissionsOverdueCount submissionsSubmittedCount submittedAndGradedCount submittedNotGradedCount
      old:submissionsSubmittedCount(startDate:"2000-01-01T00:00:00Z",endDate:"2001-01-01T00:00:00Z")
    }""", pid)
    connection(f"file-user-{label}", "filesConnection", f'filter: {{userId:"{student}"}}', pid)
for key in ["submittedSince", "gradedSince", "updatedSince"]:
    for year in [2000, 2100]:
        connection(f"{key}-{year}", "submissionsConnection", f'filter: {{{key}:"{year}-01-01T00:00:00Z"}}')
for label, args in [
    ("due", 'filter:{dueBetween:{start:"2000-01-01T00:00:00Z",end:"2001-01-01T00:00:00Z"}}'),
    ("section", 'filter:{sectionIds:["999999"]}'),
    ("peer", 'filter:{includePeerReviewSubmissions:true}'),
    ("order", 'orderBy:[{field:gradedAt,direction:descending},{field:_id}]'),
]:
    connection(label, "submissionsConnection", args)
connection("file-search", "filesConnection", 'filter:{searchTerm:"nonexistent"}')
connection("file-missing", "filesConnection", 'filter:{userId:"999999"}')
course("all-submissions", "allSubmissions { _id }")
CASES.append(("users-var", 'query X($id:ID!, $ids:[ID!]) { course(id:$id) { usersConnection(filter:{userIds:$ids}) { nodes { _id } } } }', {"id":str(C), "ids":[str(student)]}, T))

# Make tag and filename filtering observable, even on an otherwise empty course.
tags = f"""
INSERT INTO group_categories(id, name, context_type, context_id, root_account_id, non_collaborative)
VALUES (91, 'Tags', 'Course', {C}, 1, true);
INSERT INTO groups(id, name, context_type, context_id, root_account_id, account_id, group_category_id,
                   workflow_state, created_at, updated_at, uuid, non_collaborative)
VALUES (91, 'Blue', 'Course', {C}, 1, 1, 91, 'available', now(), now(), 'test-blue', true);
"""
files = f"""
INSERT INTO attachments(id, context_type, context_id, root_account_id, display_name, file_state)
VALUES (91, 'Course', {C}, 1, 'File A', 'available'), (92, 'Course', {C}, 1, 'File B', 'available');
"""
for who, pid in [("admin", AD), ("teacher", T), ("student", ST)]:
    CASES.append((f"seed-tags-{who}", f'''{{ course(id:"{C}") {{
        groupSets(includeNonCollaborative:true) {{ _id }}
        groupsConnection(includeNonCollaborative:true) {{ nodes {{ _id }} }}
        hidden:groupSets(includeNonCollaborative:false) {{ _id }}
    }} }}''', {}, pid, "w", tags))
CASES.append(("seed-file", f'''{{ course(id:"{C}") {{
    filesConnection(filter:{{searchTerm:"le a"}}) {{ nodes {{ _id }} }}
}} }}''', {}, T, "w", files))
