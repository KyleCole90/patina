# w22 graphql gate 1, part 2: module/locked attachments, module-locked topics,
# ISO8601DateTime dashboard dates, CreateDiscussionTopic assignment dates
import json, os
HERE = "/scratch/wt/w22-graphql/rust/scripts/graphql/w22"
DD = json.load(open(os.path.join(HERE, "../../graphql-discussions/docs.json")))
GQ = DD["GetDiscussionQuery_apollo"]
t, st, op = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
def gq(topic):
    return {"discussionID": str(S[topic]), "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True,
            "userSearchId": None, "filter": "all", "unreadBefore": None}
def stats(sd, ed):
    return {"userId": str(S["student_id"]), "startDate": sd, "endDate": ed}
def cw(sd=None, ed=None):
    return {"userId": str(S["student_id"]), "first": 10, "startDate": sd, "endDate": ed, "includeOverdue": False, "includeNoDueDate": False}
def ct(title, **asg):
    a = {"postToSis": False, "gradingType": "points", "importantDates": False, "assignmentGroupId": str(S["group"]),
         "peerReviews": None, "onlyVisibleToOverrides": False, "gradingStandardId": None, "forCheckpoints": False,
         "suppressAssignment": False, "assetProcessors": [], "pointsPossible": 10, "dueAt": None, "lockAt": None,
         "unlockAt": None, "assignmentOverrides": None, "courseId": str(S["course"]), "name": title}
    a.update(asg)
    return {"contextId": str(S["course"]), "contextType": "Course", "title": title, "message": f"<p>{title} body</p>",
            "published": True, "discussionType": "threaded", "requireInitialPost": False, "delayedPostAt": None,
            "lockAt": None, "allowRating": False, "onlyGradersCanRate": False, "todoDate": None, "podcastEnabled": False,
            "podcastHasStudentPosts": False, "locked": False, "expanded": False, "expandedLocked": False,
            "sortOrder": "desc", "sortOrderLocked": False, "isAnonymousAuthor": False, "anonymousState": None,
            "specificSections": "all", "groupCategoryId": None, "checkpoints": [], "assignment": a}
DS, DW, DC = "DOC_USER_COURSE_STATISTICS_APOLLO", "DOC_USER_COURSE_WORK_APOLLO", "DOC_CREATE_TOPIC_APOLLO"
CASES = []
for who, pid in (("student", st), ("teacher", t), ("outsider", op)):
    for k in ("t_gated", "t_half", "t_files", "t_topic_file"):
        CASES.append((f"gq-{k}-{who}", "", GQ, gq(k), pid, "w"))
for who, pid in (("student", st), ("teacher", t)):
    CASES += [
        (f"stats-dates-{who}", "ops_dashboard.rs", DS, stats("2026-05-01", "2026-05-31"), pid),
        (f"stats-offset-{who}", "ops_dashboard.rs", DS, stats("2026-05-01T10:00:00.5-0600", "2026-05-31T00:00:00+01:00"), pid),
        (f"stats-local-{who}", "ops_dashboard.rs", DS, stats("2026-05-01T10:00:00", "2026-05-31T23:00:00Z"), pid),
        (f"work-dates-{who}", "ops_dashboard.rs", DW, cw("2026-05-01", "2026-06-30"), pid),
        (f"work-offset-{who}", "ops_dashboard.rs", DW, cw("2026-05-01T10:00:00-05:00"), pid),
    ]
CASES += [
    ("stats-bad", "ops_dashboard.rs", DS, stats("2026-13-01", "x"), st),
    ("stats-logged-out", "ops_dashboard.rs", DS, stats("2026-05-01", "2026-05-31"), None),
    ("create-dates", "ops_wave10.rs", DC, ct("C dates", unlockAt="2027-02-01T00:00:00Z", lockAt="2027-03-01T05:00:00Z", dueAt="2027-02-15T00:00:00Z"), t, "w"),
    ("create-dates-topic-delayed", "ops_wave10.rs", DC, dict(ct("C delayed", unlockAt="2027-02-01T00:00:00Z"), delayedPostAt="2027-01-01T00:00:00Z", lockAt="2027-04-01T00:00:00Z"), t, "w"),
    ("create-dates-past-lock", "ops_wave10.rs", DC, ct("C past", lockAt="2026-01-01T07:00:00Z"), t, "w"),
    ("create-dates-student", "ops_wave10.rs", DC, ct("C st", unlockAt="2027-02-01T00:00:00Z"), st, "w"),
]
CASES += [("gq-plain-u1-student", "", GQ, gq("u1"), st, "w")]
