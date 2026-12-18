"""Inbox documents: conversations, messages, recipients, labels,
submission comments, settings, and the inbox mutations (writes)."""
CASES = []
exec(open(__file__.replace("inbox.py", "roles.py")).read())
U, U2 = str(S["student_id"]), str(S["teacher_id"])
CV, CV2 = str(S["conversation"]), str(S["conversation2"])
d = UI("GetConversationsQuery", "apollo")
base = {"userID": U, "scope": "inbox", "filter": []}
roles("convs", d, base)
for sc in ("", "unread", "starred", "sent", "archived", "bogus"):
    CASES.append((f"convs-scope-{sc or 'blank'}", d, dict(base, scope=sc), SP))
CASES += [
    ("convs-teacher-sent", d, {"userID": U2, "scope": "sent"}, TP),
    ("convs-filter-course", d, dict(base, filter=[f"course_{C}"]), SP),
    ("convs-filter-user", d, dict(base, filter=[f"user_{U2}"]), SP),
    ("convs-filter-bad", d, dict(base, filter=["course_999999"]), SP),
    ("convs-after", d, dict(base, afterConversation="MQ"), SP),
    ("convs-after-bad", d, dict(base, afterConversation="??"), SP),
    ("convs-horizon", d, dict(base, showHorizonConversations=True), SP),
    ("convs-other-user", d, {"userID": U2, "scope": "inbox"}, SP),
    ("convs-admin-other", d, {"userID": U, "scope": "inbox"}, S["admin_pid"]),
]
d = UI("GetConversationMessagesQuery", "apollo")
roles("msgs", d, {"conversationID": CV})
CASES += [("msgs-group", d, {"conversationID": CV2}, TP), ("msgs-after", d, {"conversationID": CV, "afterMessage": "MQ"}, SP)]
bad_ids("msgs", d, "conversationID", {})
d = UI("ReplyConversationQuery", "apollo")
base = {"conversationID": CV, "participants": [U, U2], "first": 5}
roles("reply", d, base)
CASES += [
    ("reply-before", d, dict(base, createdBefore="2026-01-01T00:00:00Z"), SP),
    ("reply-first1", d, dict(base, first=1), SP),
    ("reply-noparts", d, {"conversationID": CV}, SP),
    ("reply-first-huge", d, dict(base, first=9999), SP),
]
bad_ids("reply", d, "conversationID", base, SP)
d = UI("GetUserCourses", "apollo")
roles("ucourses", d, {"userID": U})
CASES += [("ucourses-horizon", d, {"userID": U, "horizonCourses": True}, SP), ("ucourses-other", d, {"userID": U2}, SP)]
d = UI("GetUserInboxLabels", "apollo")
roles("labels", d, {"userID": U}, pids=WHO[2:3] + WHO[0:1] + WHO[-1:])
d = UI("GetMyInboxSettings", "apollo")
roles("settings", d, {})
for variant in ("[inbox_sis_enabled=true]", "[inbox_sis_enabled=false]"):
    k = "sis" if "true" in variant else "nosis"
    for name, short in (("GetInboxAddressBookRecipients", "ab"), ("GetAddressBookRecipientsWithCommonCourses", "abc")):
        for form in ("apollo", "plain"):
            d = UI(name, form, variant)
            base = {"userID": U, "courseContextCode": f"course_{C}"}
            lab = f"{short}-{k}-{form}"
            roles(lab, d, base, pids=WHO[::2] if form == "plain" else WHO)
            if form == "apollo":
                CASES += [
                    (f"{lab}-ctx", d, dict(base, context=f"course_{C}"), SP),
                    (f"{lab}-ctx-students", d, dict(base, context=f"course_{C}_students"), TP),
                    (f"{lab}-ctx-teachers", d, dict(base, context=f"course_{C}_teachers"), SP),
                    (f"{lab}-ctx-group", d, dict(base, context=f"group_{S['group']}"), SP),
                    (f"{lab}-search", d, dict(base, search="Stud"), TP),
                    (f"{lab}-search-none", d, dict(base, search="zzzz"), TP),
                    (f"{lab}-after", d, dict(base, afterUser="MQ", afterContext="MQ"), TP),
                    (f"{lab}-badctx", d, dict(base, context="course_999999"), TP),
                    (f"{lab}-noccc", d, {"userID": U}, TP),
                ]
d = UI("GetTotalRecipients", "apollo")
roles("total", d, {"userID": U, "context": f"course_{C}"})
CASES += [("total-noctx", d, {"userID": U}, SP), ("total-students", d, {"userID": U2, "context": f"course_{C}_students"}, TP)]
for form in ("apollo", "plain"):
    d = UI("GetRecipientsObservers", form)
    base = {"userID": U2, "contextCode": f"course_{C}", "recipientIds": [U]}
    roles(f"obs-{form}", d, base, pids=WHO[::2])
    CASES += [(f"obs-{form}-all", d, dict(base, recipientIds=[f"course_{C}"]), TP),
              (f"obs-{form}-after", d, dict(base, after="MA"), TP),
              (f"obs-{form}-none", d, dict(base, recipientIds=[]), TP)]
d = UI("ViewableSubmissionsQuery", "apollo")
base = {"userID": U, "sort": "desc"}
roles("viewsubs", d, base)
CASES += [("viewsubs-asc", d, dict(base, sort="asc"), SP), ("viewsubs-after", d, dict(base, afterSubmission="MQ"), SP),
          ("viewsubs-filter", d, dict(base, filter=[f"course_{C}"]), SP), ("viewsubs-badsort", d, dict(base, sort="sideways"), SP),
          ("viewsubs-teacher", d, {"userID": U2}, TP)]
d = UI("GetInboxSubmissionComments", "apollo")
base = {"submissionID": str(S["submission"]), "sort": "desc"}
roles("subcomments", d, base)
CASES += [("subcomments-after", d, dict(base, afterComment="MA"), SP), ("subcomments-all-false", d, dict(base, allComments=False), SP)]
bad_ids("subcomments", d, "submissionID", base, SP)

# writes
w = "w"
d = UI("UpdateConversationParticipants", "apollo")
roles("ucp-star", d, {"conversationIds": [CV], "starred": True}, w, pids=WHO[::2])
CASES += [
    ("ucp-archive", d, {"conversationIds": [CV, CV2], "workflowState": "archived"}, SP, w),
    ("ucp-unread", d, {"conversationIds": [CV], "workflowState": "unread"}, SP, w),
    ("ucp-badstate", d, {"conversationIds": [CV], "workflowState": "exploded"}, SP, w),
    ("ucp-unsub", d, {"conversationIds": [CV], "subscribed": False}, SP, w),
    ("ucp-missing", d, {"conversationIds": ["999999"], "starred": True}, SP, w),
    ("ucp-empty", d, {"conversationIds": [], "starred": True}, SP, w),
]
d = UI("DeleteConversations", "apollo")
CASES += [("delconv", d, {"ids": [CV]}, SP, w), ("delconv-two", d, {"ids": [CV, CV2]}, TP, w),
          ("delconv-outsider", d, {"ids": [CV]}, S["outsider_pid"], w), ("delconv-missing", d, {"ids": ["999999"]}, SP, w),
          ("delconv-anon", d, {"ids": [CV]}, None, w)]
d = UI("CreateConversation", "apollo")
base = {"body": "w31 new", "recipients": [U], "subject": "w31 subj", "contextCode": f"course_{C}"}
CASES += [
    ("cc-teacher", d, base, TP, w),
    ("cc-student", d, dict(base, recipients=[U2]), SP, w),
    ("cc-bulk", d, dict(base, recipients=[U, str(S["student2_id"])], bulkMessage=True), TP, w),
    ("cc-group", d, dict(base, recipients=[U, str(S["student2_id"])], groupConversation=True), TP, w),
    ("cc-context-recip", d, dict(base, recipients=[f"course_{C}_students"]), TP, w),
    ("cc-norecip", d, dict(base, recipients=[]), TP, w),
    ("cc-badrecip", d, dict(base, recipients=["999999"]), TP, w),
    ("cc-nobody", d, dict(base, body=""), TP, w),
    ("cc-outsider", d, base, S["outsider_pid"], w),
    ("cc-observer", d, dict(base, recipients=[U2]), S["observer_pid"], w),
    ("cc-badcontext", d, dict(base, contextCode="course_999999"), TP, w),
    ("cc-anon", d, base, None, w),
]
d = UI("AddConversationMessage", "apollo")
base = {"body": "w31 add", "conversationId": CV, "recipients": [U2]}
CASES += [
    ("acm-student", d, base, SP, w),
    ("acm-teacher", d, dict(base, recipients=[U]), TP, w),
    ("acm-included", d, dict(base, includedMessages=[str(S["message1"])]), SP, w),
    ("acm-outsider", d, base, S["outsider_pid"], w),
    ("acm-missing", d, dict(base, conversationId="999999"), SP, w),
    ("acm-nobody", d, dict(base, body=""), SP, w),
]
d = UI("DeleteConversationMessages", "apollo")
CASES += [("dcm", d, {"ids": [str(S["message2"])]}, SP, w), ("dcm-other", d, {"ids": [str(S["message1"])]}, S["outsider_pid"], w),
          ("dcm-missing", d, {"ids": ["999999"]}, SP, w)]
for form in ("apollo", "plain"):
    d = UI("CreateInboxSubmissionComment", form)
    CASES += [(f"cisc-{form}-student", d, {"submissionId": str(S["submission"]), "body": "w31 c"}, SP, w),
              (f"cisc-{form}-teacher", d, {"submissionId": str(S["submission"]), "body": "w31 t"}, TP, w),
              (f"cisc-{form}-outsider", d, {"submissionId": str(S["submission"]), "body": "x"}, S["outsider_pid"], w),
              (f"cisc-{form}-missing", d, {"submissionId": "999999", "body": "x"}, SP, w)]
d = UI("InboxUpdateSubmissionsReadState", "apollo")
CASES += [("iusrs-read", d, {"submissionIds": [str(S["submission"])], "read": True}, SP, w),
          ("iusrs-unread", d, {"submissionIds": [str(S["submission"])], "read": False}, SP, w),
          ("iusrs-teacher", d, {"submissionIds": [str(S["submission"])], "read": True}, TP, w),
          ("iusrs-missing", d, {"submissionIds": ["999999"], "read": True}, SP, w)]
d = UI("CreateUserInboxLabel", "apollo")
CASES += [("cuil", d, {"names": ["w31 new"]}, SP, w), ("cuil-dup", d, {"names": ["w31 label"]}, SP, w),
          ("cuil-empty", d, {"names": [""]}, SP, w), ("cuil-many", d, {"names": ["a", "b", "a"]}, SP, w),
          ("cuil-anon", d, {"names": ["x"]}, None, w)]
d = UI("DeleteUserInboxLabel", "apollo")
CASES += [("duil", d, {"names": ["w31 label"]}, SP, w), ("duil-missing", d, {"names": ["nope"]}, SP, w)]
d = UI("UpdateMyInboxSettings", "apollo")
base = {"useSignature": True, "signature": "w31 sig", "useOutOfOffice": False}
CASES += [
    ("umis", d, {"input": base}, SP, w),
    ("umis-ooo", d, {"input": dict(base, useOutOfOffice=True, outOfOfficeFirstDate="2026-12-20", outOfOfficeLastDate="2026-12-27",
                                   outOfOfficeSubject="away", outOfOfficeMessage="gone")}, TP, w),
    ("umis-ooo-baddates", d, {"input": dict(base, useOutOfOffice=True, outOfOfficeFirstDate="2026-12-27", outOfOfficeLastDate="2026-12-20")}, TP, w),
    ("umis-long-sig", d, {"input": dict(base, signature="x" * 300)}, SP, w),
    ("umis-missing-field", d, {"input": {"useSignature": True}}, SP, w),
    ("umis-anon", d, {"input": base}, None, w),
]
