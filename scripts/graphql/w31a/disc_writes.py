"""Discussion mutations with populated, invalid and unauthorized variables."""
CASES = []
exec(open(__file__.replace("disc_writes.py", "roles.py")).read())
w = "w"
E1, R1, DEL = str(S["entry1"]), str(S["reply1"]), str(S["deleted_entry"])
S2P, OP = S["student2_pid"], S["outsider_pid"]
d = UI("CreateDiscussionEntry", "apollo")
base = {"discussionTopicId": T, "message": "<p>w31 entry</p>"}
roles("cde", d, base, w)
CASES += [
    ("cde-reply", d, dict(base, parentEntryId=E1), SP, w),
    ("cde-reply-deep", d, dict(base, parentEntryId=str(S["reply2"])), SP, w),
    ("cde-quote", d, dict(base, parentEntryId=E1, quotedEntryId=R1), S2P, w),
    ("cde-parent-missing", d, dict(base, parentEntryId="999999"), SP, w),
    ("cde-parent-deleted", d, dict(base, parentEntryId=DEL), SP, w),
    ("cde-empty", d, dict(base, message=""), SP, w),
    ("cde-file-other", d, dict(base, fileId=str(S["file"])), SP, w),
    ("cde-anon-author", d, dict(base, isAnonymousAuthor=True), SP, w),
    ("cde-graded", d, dict(base, discussionTopicId=G), S2P, w),
    ("cde-announcement", d, dict(base, discussionTopicId=str(S["announcement"])), SP, w),
    ("cde-locked", d, base, SP, w, f"UPDATE discussion_topics SET locked = true WHERE id = {T};"),
]
bad_ids("cde", d, "discussionTopicId", base, SP, w)
d = UI("UpdateDiscussionEntry", "apollo")
base = {"discussionEntryId": E1, "message": "<p>edited</p>"}
CASES += [("ude-own", d, base, SP, w), ("ude-teacher", d, base, TP, w), ("ude-other", d, base, S2P, w), ("ude-anon", d, base, None, w),
          ("ude-pin", d, dict(base, pinType="thread"), TP, w), ("ude-removeatt", d, dict(base, removeAttachment=True), SP, w),
          ("ude-deleted", d, dict(base, discussionEntryId=DEL), S2P, w), ("ude-missing", d, dict(base, discussionEntryId="999999"), SP, w),
          ("ude-nomsg", d, {"discussionEntryId": E1}, SP, w)]
d = UI("DeleteDiscussionEntry", "apollo")
CASES += [("dde-own", d, {"id": E1}, SP, w), ("dde-teacher", d, {"id": E1}, TP, w), ("dde-other", d, {"id": E1}, S2P, w),
          ("dde-already", d, {"id": DEL}, TP, w), ("dde-missing", d, {"id": "999999"}, TP, w), ("dde-anon", d, {"id": E1}, None, w)]
d = UI("RestoreDeletedDiscussionEntry", "apollo")
CASES += [("rdde-teacher", d, {"discussionEntryId": DEL}, TP, w), ("rdde-author", d, {"discussionEntryId": DEL}, S2P, w),
          ("rdde-student", d, {"discussionEntryId": DEL}, SP, w), ("rdde-live", d, {"discussionEntryId": E1}, TP, w),
          ("rdde-missing", d, {"discussionEntryId": "999999"}, TP, w)]
d = UI("UpdateDiscussionEntryParticipant", "apollo")
base = {"discussionEntryId": E1}
CASES += [("udep-read", d, dict(base, read=True), S2P, w), ("udep-unread", d, dict(base, read=False), TP, w),
          ("udep-rate", d, dict(base, rating="liked"), S2P, w), ("udep-unrate", d, dict(base, rating="not_liked"), S2P, w),
          ("udep-forced", d, dict(base, read=True, forcedReadState=True), S2P, w),
          ("udep-report", d, dict(base, reportType="inappropriate"), S2P, w), ("udep-badreport", d, dict(base, reportType="rude"), S2P, w),
          ("udep-outsider", d, dict(base, read=True), OP, w), ("udep-missing", d, {"discussionEntryId": "999999", "read": True}, SP, w),
          ("udep-observer", d, dict(base, read=True), S["observer_pid"], w)]
d = UI("UpdateDiscussionEntriesReadState", "apollo")
CASES += [("uders", d, {"discussionEntryIds": [E1, R1], "read": True}, S2P, w),
          ("uders-unread", d, {"discussionEntryIds": [E1], "read": False}, TP, w),
          ("uders-mixed", d, {"discussionEntryIds": [E1, "999999"], "read": True}, S2P, w),
          ("uders-empty", d, {"discussionEntryIds": [], "read": True}, S2P, w),
          ("uders-outsider", d, {"discussionEntryIds": [E1], "read": True}, OP, w)]
d = UI("UpdateDiscussionThreadReadState", "apollo")
CASES += [("udtrs", d, {"discussionEntryId": E1, "read": True}, S2P, w), ("udtrs-unread", d, {"discussionEntryId": E1, "read": False}, TP, w),
          ("udtrs-missing", d, {"discussionEntryId": "999999", "read": True}, S2P, w)]
d = UI("UpdateDiscussionReadState", "apollo")
CASES += [("udrs-ta", d, {"discussionTopicId": T, "read": True}, S["ta_pid"], w), ("udrs-observer", d, {"discussionTopicId": T, "read": True}, S["observer_pid"], w),
          ("udrs-missing", d, {"discussionTopicId": "999999", "read": True}, SP, w)]
d = UI("subscribeToDiscussionTopic", "apollo")
for sub in (True, False):
    roles(f"sub-{sub}", d, {"discussionTopicId": T, "subscribed": sub}, w, pids=WHO[::2])
CASES += [("sub-graded", d, {"discussionTopicId": G, "subscribed": False}, SP, w), ("sub-missing", d, {"discussionTopicId": "999999", "subscribed": True}, SP, w)]
d = UI("UpdateDiscussionTopicParticipant", "apollo")
base = {"discussionTopicId": T}
CASES += [("udtp-sort", d, dict(base, sortOrder="asc"), SP, w), ("udtp-expand", d, dict(base, expanded=True), SP, w),
          ("udtp-summary", d, dict(base, summaryEnabled=True), TP, w), ("udtp-lang", d, dict(base, preferredLanguage="fr"), SP, w),
          ("udtp-badsort", d, dict(base, sortOrder="random"), SP, w), ("udtp-outsider", d, dict(base, expanded=True), OP, w),
          ("udtp-missing", d, {"discussionTopicId": "999999", "expanded": True}, SP, w), ("udtp-anon", d, dict(base, expanded=True), None, w)]
for n, k in (("UpdateSplitScreenViewDeeplyNestedAlert", "splitScreenViewDeeplyNestedAlert"),
             ("UpdateUserDiscussionsSplitscreenView", "discussionsSplitscreenView")):
    d = UI(n, "apollo")
    CASES += [(f"{n}-on", d, {k: True}, SP, w), (f"{n}-off", d, {k: False}, TP, w), (f"{n}-anon", d, {k: True}, None, w),
              (f"{n}-null", d, {k: None}, SP, w)]
for form in ("apollo", "plain"):
    d = UI("UpdateUserGrade", form)
    gs = S["submission"]
    CASES += [(f"uug-{form}", d, {"submissionId": str(gs), "score": 7}, TP, w), (f"uug-{form}-student", d, {"submissionId": str(gs), "score": 10}, SP, w),
              (f"uug-{form}-neg", d, {"submissionId": str(gs), "score": -5}, TP, w), (f"uug-{form}-missing", d, {"submissionId": "999999", "score": 1}, TP, w),
              (f"uug-{form}-ta", d, {"submissionId": str(gs), "score": 6}, S["ta_pid"], w)]
d = UI("DeleteDiscussionTopic", "apollo")
CASES += [("ddt-teacher", d, {"id": T}, TP, w), ("ddt-student", d, {"id": T}, SP, w), ("ddt-graded", d, {"id": GW}, TP, w),
          ("ddt-ann", d, {"id": str(S["announcement"])}, TP, w), ("ddt-missing", d, {"id": "999999"}, TP, w), ("ddt-ta", d, {"id": T}, S["ta_pid"], w)]
d = UI("updateDiscussionTopic", "apollo")
CASES += [("udt-ta-lock", d, {"discussionTopicId": T, "locked": True}, S["ta_pid"], w), ("udt-ann-unpub", d, {"discussionTopicId": str(S["announcement"]), "published": False}, TP, w),
          ("udt-both", d, {"discussionTopicId": T, "locked": True, "published": False}, TP, w)]
d = UI("CreateDiscussionTopic", "apollo")
base = {"contextId": C, "contextType": "Course", "title": "w31 new topic", "message": "<p>n</p>", "published": True}
CASES += [
    ("cdt-teacher", d, base, TP, w), ("cdt-student", d, base, SP, w), ("cdt-ta", d, base, S["ta_pid"], w), ("cdt-anon", d, base, None, w),
    ("cdt-announcement", d, dict(base, isAnnouncement=True, delayedPostAt="2027-01-01T00:00:00Z"), TP, w),
    ("cdt-ann-student", d, dict(base, isAnnouncement=True), SP, w),
    ("cdt-draft", d, dict(base, published=False, requireInitialPost=True, allowRating=True, onlyGradersCanRate=True, todoDate="2026-12-25T12:00:00Z"), TP, w),
    ("cdt-anonymous", d, dict(base, anonymousState="full_anonymity"), TP, w),
    ("cdt-partial-anon-author", d, dict(base, anonymousState="partial_anonymity", isAnonymousAuthor=True), TP, w),
    ("cdt-sorted", d, dict(base, sortOrder="asc", sortOrderLocked=True, expanded=True, expandedLocked=True, discussionType="not_threaded"), TP, w),
    ("cdt-sections", d, dict(base, specificSections=str(S["section"])), TP, w),
    ("cdt-badsection", d, dict(base, specificSections="999999"), TP, w),
    ("cdt-group", d, dict(base, groupCategoryId=str(S["group_category"])), TP, w),
    # a 500 on both; its ErrorReport row holds a Ruby backtrace, so compare the response only
    ("cdt-badgroupcat", d, dict(base, groupCategoryId="999999"), TP),
    ("cdt-graded", d, dict(base, assignment={"courseId": C, "name": "w31 graded", "pointsPossible": 5, "gradingType": "points"}), TP, w),
    ("cdt-group-ctx", d, dict(base, contextId=str(S["group"]), contextType="Group"), SP, w),
    ("cdt-badctx", d, dict(base, contextId="999999"), TP, w),
    ("cdt-notitle", d, dict(base, title=None), TP, w),
    ("cdt-longtitle", d, dict(base, title="x" * 300), TP, w),
    ("cdt-podcast", d, dict(base, podcastEnabled=True, podcastHasStudentPosts=True), TP, w),
    ("cdt-lockat", d, dict(base, lockAt="2026-12-01T00:00:00Z", locked=False), TP, w),
]
d = UI("UpdateDiscussionTopic", "apollo")
base = {"discussionTopicId": T, "title": "w31 renamed", "message": "<p>u</p>"}
CASES += [
    ("udt2-teacher", d, base, TP, w), ("udt2-student", d, base, SP, w), ("udt2-anon", d, base, None, w),
    ("udt2-settings", d, dict(base, requireInitialPost=True, allowRating=True, sortOrder="asc", expanded=True, podcastEnabled=True), TP, w),
    ("udt2-unpublish-entries", d, dict(base, published=False), TP, w),
    ("udt2-anonymous-change", d, dict(base, anonymousState="full_anonymity"), TP, w),
    ("udt2-group", d, dict(base, groupCategoryId=str(S["group_category"])), TP, w),
    ("udt2-graded", d, dict(base, discussionTopicId=GW, assignment={"pointsPossible": 9}), TP, w),
    ("udt2-make-graded", d, dict(base, assignment={"courseId": C, "name": "w31 now graded", "pointsPossible": 3}), TP, w),
    ("udt2-ungrade", d, dict(base, discussionTopicId=GW, assignment={"setAssignment": False}), TP, w),
    ("udt2-sections", d, dict(base, specificSections=str(S["section"])), TP, w),
    ("udt2-notify", d, dict(base, discussionTopicId=str(S["announcement"]), notifyUsers=True), TP, w),
    ("udt2-delayed", d, dict(base, delayedPostAt="2027-02-01T00:00:00Z"), TP, w),
    ("udt2-missing", d, dict(base, discussionTopicId="999999"), TP, w),
    ("udt2-removeatt", d, dict(base, removeAttachment=True), TP, w),
]
d = UI("CreateGroupCategory", "plain")
base = {"contextId": C, "contextType": "Course", "name": "w31 gc"}
CASES += [
    ("cgc-teacher", d, base, TP, w), ("cgc-student", d, base, SP, w), ("cgc-ta", d, base, S["ta_pid"], w),
    ("cgc-groups", d, dict(base, numberOfGroups=2, selfSignup="enabled", autoLeader="first"), TP, w),
    ("cgc-perstudent", d, dict(base, numberOfStudentsPerGroup=1, randomlyAssignSynchronously=True), TP, w),
    ("cgc-bysection", d, dict(base, numberOfGroups=2, randomlyAssignBySection=True), TP, w),
    ("cgc-noname", d, dict(base, name=None), TP, w), ("cgc-dupname", d, dict(base, name="w31 gc", numberOfGroups=1), TP, w),
    ("cgc-badtype", d, dict(base, contextType="Nope"), TP, w), ("cgc-missing", d, dict(base, contextId="999999"), TP, w),
    ("cgc-account", d, dict(base, contextId=str(S["root"]), contextType="Account"), S["admin_pid"], w),
]
