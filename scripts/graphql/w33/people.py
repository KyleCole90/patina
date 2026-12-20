"""Run with the w30 seed plus w31/seed_b.rb."""
CASES = []
fields = {
    "usersConnection": "firstName lastName name shortName sortableName pronouns uuid createdAt updatedAt email sisId integrationId loginId htmlUrl avatarUrl discussionsSplitscreenView widgetDashboardConfig",
    "enrollmentsConnection": "userId courseSectionId state enrollmentState type limitPrivilegesToCourseSection endAt startAt sisImportId sisSectionId role { _id name __typename } roleLabel lastActivityAt totalActivityTime sisRole uuid htmlUrl canBeRemoved concluded assetString createdAt updatedAt user { _id name } associatedUser { _id } course { _id name } section { _id name }",
    "sectionsConnection": "name userCount sisId createdAt updatedAt students(first:2) { nodes { _id name } } allStudents(first:2) { nodes { _id } }",
    "groupsConnection": "name membersCount nonCollaborative state canMessage sisId assetString createdAt updatedAt groupCategory { _id name } membersConnection { nodes { _id } }",
    "groupSetsConnection": "name memberLimit selfSignup autoLeader nonCollaborative sisId singleTag groups { _id name } groupsConnection { nodes { _id name } } currentGroup { _id name }",
}
card = """subtitle enrollmentState enrollmentType observee isK5Subject useClassicFont canManage
canReadAnnouncements canChangeCoursePublishState image color position defaultView pagesUrl frontPageTitle
term { _id name } links { cssClass hidden icon label path }"""
for role in ("teacher","student","admin","observer","outsider"):
    for key, selection in fields.items():
        query = f'{key}(first:2) {{ nodes {{ _id {selection} }} }}'
        CASES.append((role+"-"+key, '{ course(id:%s) { %s } }' % (S["course"],query), {}, S[role+"_pid"]))
    CASES.append((role+"-card", '{ course(id:%s) { dashboardCard { %s } } }' % (S["course"],card), {}, S[role+"_pid"]))
    CASES.append((role+"-user", '{ user(id:%s) { %s } }' % (S["student_id"],fields["usersConnection"]), {}, S[role+"_pid"]))
for role in ("student","admin","teacher","outsider"):
    CASES.append((role+"-preferences",'''{user(id:%s) { notificationPreferences {
      sendScoresInEmails sendObservedNamesInNotifications readPrivacyNoticeDate
      channels { id _id path pathType createdAt updatedAt notificationPolicies {
         id _id communicationChannelId frequency createdAt updatedAt notification { id _id name category }
      } }
    } } }''' % S["student_id"],{},S[role+"_pid"],"w"))
    CASES.append((role+"-memberships",'''{user(id:%s) {
      enrollments { _id type state } enrollmentsConnection(first:2) { nodes { _id type state } }
      groups { _id name } groupMemberships { _id state } inboxLabels
      activityStream { summary { type count unreadCount notificationCategory } }
    } }''' % S["student_id"],{},S[role+"_pid"]))

# The unfiltered scope has no ORDER BY. Exercise each role even if its
# enrollment falls off the first page on one of the restored databases.
for target in ("student", "teacher", "observer", "ta"):
    query = """{ course(id:%s) {
      enrollmentsConnection(filter:{userIds:["%s"]}) { nodes { _id %s } }
    } }""" % (S["course"], S[target + "_id"], fields["enrollmentsConnection"])
    for role in ("admin", "teacher", "student", "observer", "outsider"):
        CASES.append((f"{role}-enrollment-{target}", query, {}, S[role + "_pid"]))
