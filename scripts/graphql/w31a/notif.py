"""Notifications, announcements and the dashboard notification widgets."""
CASES = []
exec(open(__file__.replace("notif.py", "roles.py")).read())
U, R = str(S["student_id"]), str(S["root"])
w = "w"
d = UI("GetAccountNotificationPreferences", "apollo")
roles("acct-get", d, {"accountId": R, "userId": U}, w)
CASES += [("acct-get-own-teacher", d, {"accountId": R, "userId": str(S["teacher_id"])}, TP, w),
          ("acct-get-missing", d, {"accountId": "999999", "userId": U}, SP, w),
          ("acct-get-baduser", d, {"accountId": R, "userId": "999999"}, SP, w)]
d = UI("UpdateAccountNotificationPreferences", "apollo")
CASES += [
    ("acct-upd-policy", d, {"accountId": R, "channelId": str(S["channel"]), "category": "Grading", "frequency": "daily"}, SP, w),
    ("acct-upd-never", d, {"accountId": R, "channelId": str(S["channel"]), "category": "Due_Date", "frequency": "never"}, SP, w),
    ("acct-upd-scores", d, {"accountId": R, "sendScoresInEmails": True}, SP, w),
    ("acct-upd-observed", d, {"accountId": R, "sendObservedNamesInNotifications": True}, S["observer_pid"], w),
    ("acct-upd-privacy", d, {"accountId": R, "hasReadPrivacyNotice": True}, SP, w),
    ("acct-upd-partial", d, {"accountId": R, "channelId": str(S["channel"]), "frequency": "never"}, SP, w),
    ("acct-upd-otherchannel", d, {"accountId": R, "channelId": "1", "category": "Grading", "frequency": "never"}, SP, w),
    ("acct-upd-badcat", d, {"accountId": R, "channelId": str(S["channel"]), "category": "Nope", "frequency": "never"}, SP, w),
    ("acct-upd-noacct", d, {"sendScoresInEmails": True}, SP, w),
    ("acct-upd-missing", d, {"accountId": "999999", "sendScoresInEmails": True}, SP, w),
    ("acct-upd-anon", d, {"accountId": R, "sendScoresInEmails": True}, None, w),
]
d = UI("GetNotificationPreferences", "apollo")
roles("course-get", d, {"courseId": C, "userId": U}, w)
CASES.append(("course-get-observer-self", d, {"courseId": C, "userId": str(S["observer_id"])}, S["observer_pid"], w))
d = UI("UpdateCourseNotificationPreferences", "apollo")
CASES += [("course-upd-ta", d, {"courseId": C, "enabled": False}, S["ta_pid"], w),
          ("course-upd-observer", d, {"courseId": C, "channelId": str(S["channel"]), "category": "Grading", "frequency": "weekly"}, S["observer_pid"], w),
          ("course-upd-badfreq", d, {"courseId": C, "channelId": str(S["channel"]), "category": "Grading", "frequency": "hourly"}, SP, w),
          ("course-upd-course2", d, {"courseId": str(S["course2"]), "enabled": False}, SP, w),
          ("course-upd-outsider", d, {"courseId": C, "enabled": False}, S["outsider_pid"], w)]
d = UI("GetUserEnrollments", "apollo")
roles("enr", d, {"userId": U})
CASES += [("enr-other", d, {"userId": str(S["teacher_id"])}, SP), ("enr-missing", d, {"userId": "999999"}, SP)]
d = UI("GetDashboardNotifications", "plain")
roles("dash", d, {}, w)
CASES.append(("dash-expired", d, {}, SP, w, f"UPDATE account_notifications SET end_at = '2026-12-02' WHERE id = {S['account_notification']};"))
CASES.append(("dash-invite", d, {}, S["outsider_pid"], w,
              f"INSERT INTO enrollments (user_id, course_id, course_section_id, root_account_id, type, workflow_state, role_id, created_at, updated_at, uuid) "
              f"SELECT {S['outsider_pid']}, {C}, {S['section']}, {S['root']}, 'StudentEnrollment', 'invited', id, now(), now(), 'w31invite' FROM roles WHERE name = 'StudentEnrollment' AND workflow_state = 'built_in' LIMIT 1;"))
d = UI("DismissAccountNotification", "plain")
CASES += [("dismiss", d, {"notificationId": str(S["account_notification"])}, SP, w),
          ("dismiss-missing", d, {"notificationId": "999999"}, SP, w),
          ("dismiss-garbage", d, {"notificationId": "abc"}, SP, w),
          ("dismiss-anon", d, {"notificationId": str(S["account_notification"])}, None, w)]
d = UI("GetUserAnnouncements", "plain")
base = {"userId": U, "first": 10}
roles("ann", d, base)
CASES += [
    ("ann-read", d, dict(base, readState="read"), SP), ("ann-unread", d, dict(base, readState="unread"), SP),
    ("ann-badstate", d, dict(base, readState="sideways"), SP), ("ann-first1", d, dict(base, first=1), SP),
    ("ann-after", d, dict(base, first=1, after="MQ"), SP), ("ann-after-bad", d, dict(base, after="!!"), SP),
    ("ann-first0", d, dict(base, first=0), SP), ("ann-first-neg", d, dict(base, first=-1), SP),
    ("ann-first-huge", d, dict(base, first=500), SP),
    ("ann-observer", d, dict(base, userId=str(S["observer_id"]), observedUserId=U), S["observer_pid"]),
    ("ann-observer-bad", d, dict(base, userId=str(S["observer_id"]), observedUserId=str(S["student2_id"])), S["observer_pid"]),
    ("ann-teacher", d, dict(base, userId=str(S["teacher_id"])), TP),
]
d = UI("UpdateAnnouncementReadState", "plain")
A = str(S["announcement"])
CASES += [("annrs-read", d, {"discussionTopicId": A, "read": True}, SP, w),
          ("annrs-unread", d, {"discussionTopicId": str(S["announcement2"]), "read": False}, SP, w),
          ("annrs-observer", d, {"discussionTopicId": A, "read": True}, S["observer_pid"], w),
          ("annrs-outsider", d, {"discussionTopicId": A, "read": True}, S["outsider_pid"], w),
          ("annrs-topic", d, {"discussionTopicId": T, "read": True}, SP, w),
          ("annrs-missing", d, {"discussionTopicId": "999999", "read": True}, SP, w)]
d = UI("GetUserConversations", "plain")
roles("uconv", d, {"userId": U, "first": 5})
CASES += [("uconv-unread", d, {"userId": U, "first": 5, "scope": "unread"}, SP), ("uconv-first1", d, {"userId": U, "first": 1}, SP),
          ("uconv-teacher", d, {"userId": str(S["teacher_id"]), "first": 5, "scope": "sent"}, TP)]
for form in ("apollo", "plain"):
    d = UI("GetCourseInstructorsPaginated", form)
    base = {"courseIds": [C], "first": 10}
    roles(f"instr-{form}", d, base, pids=WHO if form == "plain" else WHO[::2])
    CASES += [(f"instr-{form}-two", d, dict(base, courseIds=[C, str(S["course2"])]), SP),
              (f"instr-{form}-types", d, dict(base, enrollmentTypes=["TeacherEnrollment"]), SP),
              (f"instr-{form}-after", d, dict(base, first=1, after="MQ"), SP),
              (f"instr-{form}-observer", d, dict(base, observedUserId=U), S["observer_pid"]),
              (f"instr-{form}-missing", d, dict(base, courseIds=["999999"]), SP)]
