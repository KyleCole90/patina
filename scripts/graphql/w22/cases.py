# w22 graphql gate 1: UpdateDiscussionTopic where the assignment's dates differ from the topic's
import copy
BASEV = {
 "title": "assignment topic title", "message": "<p>assignment topic message</p>",
 "podcastEnabled": False, "discussionType": "threaded", "podcastHasStudentPosts": False,
 "published": True, "delayedPostAt": None, "lockAt": None,
 "assignment": {"postToSis": False, "gradingType": "points", "importantDates": False,
   "assignmentGroupId": str(S["group"]), "peerReviews": None, "onlyVisibleToOverrides": False,
   "gradingStandardId": None, "forCheckpoints": False, "suppressAssignment": False, "assetProcessors": [],
   "pointsPossible": 10, "dueAt": None, "lockAt": None, "unlockAt": None, "assignmentOverrides": None,
   "setAssignment": True},
 "checkpoints": [], "groupCategoryId": None, "specificSections": "all", "locked": False,
 "requireInitialPost": False, "todoDate": None, "allowRating": False, "onlyGradersCanRate": False,
 "expanded": False, "expandedLocked": False, "sortOrder": "desc", "sortOrderLocked": False,
 "removeAttachment": False, "notifyUsers": False,
}
def v(topic, top=None, asg=None, drop=()):
    out = copy.deepcopy(BASEV); out["discussionTopicId"] = str(S[topic])
    out.update(top or {}); out["assignment"].update(asg or {})
    for k in drop: out["assignment"].pop(k, None)
    return out
F, D = "ops_wave10.rs", "DOC_UPDATE_TOPIC_APOLLO"
t, st, op = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
SPEC = {"dueAt": "2024-04-06T00:00:00Z", "unlockAt": "2024-04-05T00:00:00Z", "lockAt": "2024-04-07T00:00:00Z"}
UTC = f"UPDATE users SET time_zone = NULL WHERE id = (SELECT user_id FROM pseudonyms WHERE id = {t});"
CASES = [
 ("spec-dates", F, D, v("g1", asg=SPEC), t, "w", UTC),
 ("spec-dates-override", F, D, v("g1", asg=dict(SPEC, assignmentOverrides=[{"studentIds": [str(S["student_id"])], "dueAt": None, "unlockAt": None, "lockAt": None}])), t, "w", UTC),
 ("lock-local-midnight", F, D, v("g2", asg={"lockAt": "2027-01-10T07:00:00Z"}), t, "w", UTC),
 ("unlock-future", F, D, v("g3", asg={"unlockAt": "2027-02-01T00:00:00Z", "lockAt": "2027-03-01T00:00:00Z"}), t, "w", UTC),
 ("topic-delayed-and-asg-unlock", F, D, v("g4", top={"delayedPostAt": "2027-01-01T00:00:00Z"}, asg={"unlockAt": "2027-02-01T00:00:00Z"}), t, "w", UTC),
 ("topic-delayed-same-as-asg", F, D, v("g4", top={"delayedPostAt": "2027-02-01T00:00:00Z", "lockAt": "2027-03-01T00:00:00Z"}, asg={"unlockAt": "2027-02-01T00:00:00Z", "lockAt": "2027-03-01T00:00:00Z"}), t, "w", UTC),
 ("asg-without-date-keys", F, D, v("g5", top={"lockAt": "2027-03-03T12:00:00Z"}, drop=("lockAt", "unlockAt")), t, "w", UTC),
 ("topic-lock-asg-past", F, D, v("g6", top={"lockAt": "2027-05-05T05:00:00Z"}, asg={"lockAt": "2020-01-01T00:00:00Z"}), t, "w", UTC),
 ("convert-ungraded", F, D, v("u1", asg={"unlockAt": "2027-02-01T00:00:00Z", "lockAt": "2027-03-01T06:00:00Z", "dueAt": "2027-02-15T00:00:00Z"}, drop=("setAssignment",)), t, "w", UTC),
 ("student", F, D, v("g1", asg=SPEC), st, "w"),
 ("outsider", F, D, v("g1", asg=SPEC), op, "w"),
 ("logged-out", F, D, v("g1", asg=SPEC), None, "w"),
]
MIN = {"discussionTopicId": str(S["g1"]), "title": "min title", "message": "<p>min</p>", "groupCategoryId": None,
       "assignment": {"assignmentGroupId": str(S["group"]), "pointsPossible": 10, "setAssignment": True}}
MIN2 = dict(MIN, published=True, discussionType="threaded", allowRating=True, todoDate=None, lockAt=None)
CASES += [("min-keys", F, D, MIN, t, "w", UTC), ("min2-keys", F, D, MIN2, t, "w", UTC)]
UNG = {k: v for k, v in BASEV.items() if k != "assignment"}
CASES += [("ungraded-content", F, D, dict(UNG, discussionTopicId=str(S["u1"]), message="<p>new msg</p>"), t, "w", UTC)]
