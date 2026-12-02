import json as _json
QUERY = _json.load(open("/home/kyle/dev/canvas-lms/rust/scripts/graphql/w12/topic_docs.json"))["UpdateDiscussionTopic"]

def req(dt_key, title, only_vis, cps):
    return {
        "operationName": "UpdateDiscussionTopic",
        "variables": {
            "discussionTopicId": "{%s}" % dt_key,
            "title": title,
            "message": None,
            "podcastEnabled": False,
            "discussionType": "threaded",
            "podcastHasStudentPosts": False,
            "published": True,
            "delayedPostAt": None,
            "lockAt": None,
            "assignment": {
                "postToSis": False,
                "gradingType": "points",
                "importantDates": False,
                "assignmentGroupId": "{ag_id}",
                "peerReviews": None,
                "onlyVisibleToOverrides": only_vis,
                "gradingStandardId": None,
                "forCheckpoints": True,
                "suppressAssignment": False,
                "assetProcessors": [],
                "setAssignment": True,
            },
            "checkpoints": cps,
            "groupCategoryId": None,
            "specificSections": "all",
            "locked": False,
            "requireInitialPost": False,
            "todoDate": None,
            "allowRating": False,
            "onlyGradersCanRate": False,
            "expanded": False,
            "expandedLocked": False,
            "sortOrder": "desc",
            "sortOrderLocked": False,
            "removeAttachment": True,
            "setCheckpoints": True,
            "notifyUsers": False,
        },
        "query": QUERY,
    }

body1 = req(
    "dt1_id",
    "Graded Discussion Topic with checkpoints and Student enrolled in multiple sections",
    True,
    [
        {"checkpointLabel": "reply_to_topic", "pointsPossible": 5, "dates": [{"type": "override", "dueAt": "2031-03-15T15:00:00Z", "setType": "ADHOC", "studentIds": ["{s1_id}"], "unlockAt": None, "lockAt": None}], "repliesRequired": 3},
        {"checkpointLabel": "reply_to_entry", "pointsPossible": 7, "dates": [{"type": "override", "dueAt": "2031-03-16T15:00:00Z", "setType": "ADHOC", "studentIds": ["{s1_id}"], "unlockAt": None, "lockAt": None}], "repliesRequired": 3},
    ],
)

body2 = req(
    "dt2_id",
    "cp topic 2 updated",
    False,
    [
        {"checkpointLabel": "reply_to_topic", "pointsPossible": 5, "dates": [
            {"type": "everyone", "dueAt": "2031-03-18T15:00:00Z", "unlockAt": None, "lockAt": None},
            {"type": "override", "dueAt": "2031-03-19T15:00:00Z", "setType": "ADHOC", "studentIds": ["{s2_id}"], "unlockAt": None, "lockAt": None},
        ], "repliesRequired": 2},
        {"checkpointLabel": "reply_to_entry", "pointsPossible": 6, "dates": [
            {"type": "everyone", "dueAt": "2031-03-20T15:00:00Z", "unlockAt": None, "lockAt": None},
            {"type": "override", "dueAt": "2031-03-21T15:00:00Z", "setType": "ADHOC", "studentIds": ["{s2_id}"], "unlockAt": None, "lockAt": None},
        ], "repliesRequired": 2},
    ],
)

steps = [
    ("logged out refused", "POST", "/api/graphql", body1, None),
    ("student refused", "POST", "/api/graphql", body1, "s1_pid"),
    ("everyone to adhoc + points change", "POST", "/api/graphql", body1, "teacher_pid"),
    ("adhoc to everyone + section override", "POST", "/api/graphql", body2, "teacher_pid"),
]
mask = {"id"}
sort = {"checkpoints": "tag"}
