"""Discussion post page reads: GetDiscussionQuery (both pin variants),
subentries, root entries, mentionable users, preferred language,
student entries, entry count, course user, topic for edit."""
CASES = []
exec(open(__file__.replace("disc_reads.py", "roles.py")).read())
for variant in ("[ENV.discussion_pin_post=True]", "[ENV.discussion_pin_post=False]"):
    d = UI("GetDiscussionQuery", "apollo", variant)
    k = "pin" if "True" in variant else "nopin"
    base = {"discussionID": T, "perPage": 20, "page": "MA", "rootEntries": True, "filter": "all", "sort": "desc"}
    roles(f"gdq-{k}", d, base)
    CASES += [
        (f"gdq-{k}-page2", d, dict(base, perPage=2, page="MQ"), TP),
        (f"gdq-{k}-page-big", d, dict(base, perPage=2, page="OTk"), TP),
        (f"gdq-{k}-page-bad", d, dict(base, page="!!"), TP),
        (f"gdq-{k}-per0", d, dict(base, perPage=0), TP),
        (f"gdq-{k}-per-neg", d, dict(base, perPage=-1), TP),
        (f"gdq-{k}-per-huge", d, dict(base, perPage=1000), TP),
        (f"gdq-{k}-search", d, dict(base, searchTerm="reply", rootEntries=False), TP),
        (f"gdq-{k}-search-student", d, dict(base, searchTerm="root"), SP),
        (f"gdq-{k}-unread", d, dict(base, filter="unread"), TP),
        (f"gdq-{k}-deleted", d, dict(base, filter="deleted"), TP),
        (f"gdq-{k}-drafts", d, dict(base, filter="drafts"), TP),
        (f"gdq-{k}-badfilter", d, dict(base, filter="nope"), TP),
        (f"gdq-{k}-user", d, dict(base, userSearchId=str(S["student_id"])), TP),
        (f"gdq-{k}-unreadbefore", d, dict(base, unreadBefore="2026-12-01T00:00:00Z"), SP),
        (f"gdq-{k}-asc", d, dict(base, sort="asc"), SP),
        (f"gdq-{k}-notroot", d, dict(base, rootEntries=False), SP),
        (f"gdq-{k}-graded-student", d, dict(base, discussionID=G), SP),
        (f"gdq-{k}-graded-observer", d, dict(base, discussionID=G), S["observer_pid"]),
        (f"gdq-{k}-announcement", d, dict(base, discussionID=str(S["announcement"])), SP),
        (f"gdq-{k}-group-topic", d, dict(base, discussionID=str(S["group_topic"])), SP),
        (f"gdq-{k}-noperpage", d, {"discussionID": T}, TP),
    ]
    bad_ids(f"gdq-{k}", d, "discussionID", base)
d = UI("GetDiscussionSubentriesQuery", "apollo")
base = {"discussionEntryID": str(S["entry1"]), "first": 20, "sort": "asc", "courseID": C}
roles("subs", d, base)
CASES += [
    ("subs-deep", d, dict(base, discussionEntryID=str(S["reply1"])), TP),
    ("subs-first1", d, dict(base, first=1), TP),
    ("subs-last1", d, dict(base, first=None, last=1), TP),
    ("subs-after", d, dict(base, after="MA"), TP),
    ("subs-before", d, dict(base, before="MQ", first=None, last=5), TP),
    ("subs-relative", d, dict(base, relativeEntryId=str(S["reply1"]), includeRelativeEntry=True, beforeRelativeEntry=False), TP),
    ("subs-relative-before", d, dict(base, relativeEntryId=str(S["reply2"]), includeRelativeEntry=False, beforeRelativeEntry=True), TP),
    ("subs-first-huge", d, dict(base, first=5000), TP),
    ("subs-first-neg", d, dict(base, first=-3), TP),
    ("subs-deleted", d, dict(base, discussionEntryID=str(S["deleted_entry"])), TP),
]
bad_ids("subs", d, "discussionEntryID", base)
d = UI("GetDiscussionEntryAllRootEntriesQuery", "apollo")
roles("roots", d, {"discussionEntryID": str(S["reply2"])})
for k in ("entry1", "entry2", "entry3", "deleted_entry"):
    CASES.append((f"roots-{k}", d, {"discussionEntryID": str(S[k])}, TP))
bad_ids("roots", d, "discussionEntryID", {})
d = UI("GetMentionableUsers", "apollo")
roles("mention", d, {"discussionTopicId": T, "searchTerm": "W30"})
CASES += [
    ("mention-empty", d, {"discussionTopicId": T, "searchTerm": ""}, TP),
    ("mention-one", d, {"discussionTopicId": T, "searchTerm": "W"}, TP),
    ("mention-student2", d, {"discussionTopicId": T, "searchTerm": "Student2"}, SP),
    ("mention-after", d, {"discussionTopicId": T, "searchTerm": "W3", "after": "MQ"}, TP),
    ("mention-group", d, {"discussionTopicId": str(S["group_topic"]), "searchTerm": "W3"}, SP),
]
bad_ids("mention", d, "discussionTopicId", {"searchTerm": "W30"})
d = UI("GetPreferredLanguage", "apollo")
roles("lang", d, {"discussionTopicId": T})
bad_ids("lang", d, "discussionTopicId", {})
d = UI("GetStudentEntriesDiscussionQuery", "plain")
base = {"discussionID": T, "perPage": 20, "discussionPageAmount": 20, "userSearchId": str(S["student_id"])}
roles("sentries", d, base)
CASES += [
    ("sentries-cursor", d, dict(base, perPage=1, cursor="MA"), TP),
    ("sentries-cursor-bad", d, dict(base, cursor="zz"), TP),
    ("sentries-nouser", d, dict(base, userSearchId=None), TP),
    ("sentries-s2", d, dict(base, userSearchId=str(S["student2_id"])), SP),
    ("sentries-graded", d, dict(base, discussionID=G), TP),
]
bad_ids("sentries", d, "discussionID", base)
for form in ("apollo", "plain"):
    d = UI("GetDiscussionTopicEntryCount", form)
    roles(f"count-{form}", d, {"discussionTopicId": T})
    bad_ids(f"count-{form}", d, "discussionTopicId", {})
    d = UI("GetCourseUserQuery", form)
    roles(f"cuser-{form}", d, {"courseId": C})
    bad_ids(f"cuser-{form}", d, "courseId", {})
d = UI("GetDiscussionTopicForEdit", "apollo")
roles("edit", d, {"discussionTopicId": T})
for k in ("graded_topic", "announcement", "group_topic"):
    CASES.append((f"edit-{k}", d, {"discussionTopicId": str(S[k])}, TP))
bad_ids("edit", d, "discussionTopicId", {})
for form in ("apollo", "plain"):
    for n in ("GetCourseQuery", "GetCourseName"):
        d = UI(n, form)
        roles(f"{n}-{form}", d, {"courseId": C}, pids=WHO[::3])
        bad_ids(f"{n}-{form}", d, "courseId", {})
    d = UI("GetGroupQuery", form)
    roles(f"group-{form}", d, {"groupId": str(S["group"])}, pids=WHO[::2])
    bad_ids(f"group-{form}", d, "groupId", {})
d = UI("GetStudentDiscussionQuery", "plain")
base = {"discussionID": T, "perPage": 20, "userSearchId": str(S["student_id"])}
roles("sdq", d, base)
CASES += [("sdq-nouser", d, dict(base, userSearchId=None), TP), ("sdq-first-huge", d, dict(base, perPage=5000), TP),
          ("sdq-graded", d, dict(base, discussionID=G), SP)]
bad_ids("sdq", d, "discussionID", base)
d = UI("GetDiscussionEntriesByStudentQuery", "plain")
base = {"discussionID": T, "userSearchId": str(S["student_id"])}
roles("debs", d, base)
CASES += [("debs-s2", d, dict(base, userSearchId=str(S["student2_id"])), TP), ("debs-baduser", d, dict(base, userSearchId="999999"), TP)]
bad_ids("debs", d, "discussionID", base)
d = UI("GetSubmissionByAssignmentQuery", "plain")
roles("sba", d, {"assignmentId": str(S["graded_assignment"])})
bad_ids("sba", d, "assignmentId", {}, pid=SP)
