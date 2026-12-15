"""Topic workflow and assignment removal boundary cases."""
CASES = []
def edit(label, key, sql="", **fields):
    CASES.append((label, "ops_wave10.rs", "DOC_UPDATE_TOPIC_APOLLO", dict(discussionTopicId=str(S[key]), **fields),
                  S["teacher_pid"], "w", sql))
for state in ("deleted", "unpublished", "locked"):
    edit("announcement-" + state, "ann1", f"UPDATE discussion_topics SET workflow_state='{state}' WHERE id={S['ann1']}", title="News")
edit("group-publish", "gtopic", f"UPDATE discussion_topics SET workflow_state='unpublished' WHERE id={S['gtopic']}", published=True)
edit("group-announce", "gtopic", f"UPDATE discussion_topics SET type='Announcement' WHERE id={S['gtopic']}", title="News")
edit("group-category", "gtopic", groupCategoryId=str(S["gcat"]))
edit("group-checkpoints", "gtopic", setCheckpoints=False)
edit("old-assignment", "u1", f"UPDATE discussion_topics SET old_assignment_id={S['g1_asg']} WHERE id={S['u1']}", assignment={"pointsPossible": 5})
for flag in (True, False):
    edit("deleted-assignment-" + str(flag), "g1", f"UPDATE assignments SET workflow_state='deleted' WHERE id={S['g1_asg']}",
         assignment={"setAssignment": flag, "pointsPossible": 7})
for name, args in (("empty", {}), ("unchanged", {"pointsPossible": 10}),
                   ("same-group", {"assignmentGroupId": str(S["group"])}),
                   ("only-visible", {"onlyVisibleToOverrides": False}), ("overrides", {"assignmentOverrides": []}),
                   ("peer-null", {"peerReviews": None}), ("negative", {"pointsPossible": -1}), ("null", {"pointsPossible": None}),
                   ("dates", {"dueAt": "2027-03-01T12:00:00Z", "lockAt": "2027-02-01T12:00:00Z"}),
                   ("suppress", {"suppressAssignment": True}), ("peer", {"peerReviews": True}),
                   ("group", {"assignmentGroupId": "999999999"}), ("standard", {"gradingStandardId": "99999999"})):
    edit("remove-" + name, "g1", assignment=dict(setAssignment=False, **args))
for key in ("g1", "u1"):
    edit("delete-list-" + key, key, setCheckpoints=False, checkpoints=[
        {"checkpointLabel": label, "dates": [{"type": "everyone", "dueAt": None}],
         "pointsPossible": 5, "repliesRequired": 1} for label in ("reply_to_topic", "reply_to_entry")])
for extra in ({}, {"pointsPossible": -1}):
    edit("remove-invalid-override" + ("-and-points" if extra else ""), "g1",
         assignment=dict(setAssignment=False, assignmentOverrides=[{"courseSectionId": "99999999"}], **extra))
