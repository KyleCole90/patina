"""Course notification settings: GetNotificationPreferences and
UpdateCourseNotificationPreferences (both apollo)."""
CASES = []
C, U = str(S["course"]), str(S["student_id"])
who = [("teacher", S["teacher_pid"]), ("student", S["student_pid"]), ("outsider", S["outsider_pid"]),
       ("admin", S["admin_pid"]), ("anon", None)]
d = UI("GetNotificationPreferences", "apollo")
for w, pid in who:
    CASES.append((f"get-{w}", d, {"courseId": C, "userId": U}, pid, "w"))
CASES.append(("get-own-teacher", d, {"courseId": C, "userId": str(S["teacher_id"])}, S["teacher_pid"], "w"))
CASES.append(("get-missing-course", d, {"courseId": "999999", "userId": U}, S["student_pid"], "w"))
CASES.append(("get-disabled", d, {"courseId": C, "userId": U}, S["student_pid"], "w",
              f"INSERT INTO notification_policy_overrides (context_id, context_type, communication_channel_id, workflow_state, created_at, updated_at) "
              f"VALUES ({C}, 'Course', {S['channel']}, 'disabled', now(), now());"))
CASES.append(("get-scores-pref", d, {"courseId": C, "userId": U}, S["student_pid"], "w",
              f"UPDATE users SET preferences = E'---\\n:send_scores_in_emails: true\\n' WHERE id = {U};"))
m = UI("UpdateCourseNotificationPreferences", "apollo")
st = S["student_pid"]
CASES += [
    ("upd-disable", m, {"courseId": C, "enabled": False}, st, "w"),
    ("upd-enable", m, {"courseId": C, "enabled": True}, st, "w"),
    ("upd-scores", m, {"courseId": C, "sendScoresInEmails": True}, st, "w"),
    ("upd-scores-false", m, {"courseId": C, "sendScoresInEmails": False}, st, "w"),
    ("upd-policy-new", m, {"courseId": C, "channelId": str(S["channel"]), "category": "Grading", "frequency": "weekly"}, st, "w"),
    ("upd-policy-existing", m, {"courseId": C, "channelId": str(S["channel"]), "category": "Due_Date", "frequency": "never"}, st, "w"),
    ("upd-policy-same", m, {"courseId": C, "channelId": str(S["channel"]), "category": "Due_Date", "frequency": "daily"}, st, "w"),
    ("upd-trio-missing", m, {"courseId": C, "channelId": str(S["channel"]), "frequency": "never"}, st, "w"),
    ("upd-other-channel", m, {"courseId": C, "channelId": "1", "category": "Grading", "frequency": "never"}, st, "w"),
    ("upd-missing-course", m, {"courseId": "999999", "enabled": False}, st, "w"),
    ("upd-teacher", m, {"courseId": C, "enabled": False}, S["teacher_pid"], "w"),
    ("upd-anon", m, {"courseId": C, "enabled": False}, None, "w"),
]

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['GetNotificationPreferences:apollo', 'UpdateCourseNotificationPreferences:apollo']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
