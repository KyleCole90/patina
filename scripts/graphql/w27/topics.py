"""From this directory run ../w22/probe.py topics.py after seed.rb."""
from runpy import run_path

def cases(path):
    return run_path(path, init_globals={"S": S})["CASES"]

CASES = cases("../w26/states.py")
CASES += [c for c in cases("../w26/broadcasts.py") if c[0] == "graded-ann"]
CASES += [c for c in cases("../w26/topics.py") if c[0] in {"child", "linked", "checkpoint-empty", "remove-flags"}]

def edit(label, key, pid=S["teacher_pid"], sql="", **fields):
    CASES.append((label, "ops_wave10.rs", "DOC_UPDATE_TOPIC_APOLLO",
                  dict(discussionTopicId=str(S[key]), **fields), pid, "w", sql))

remove = {"setAssignment": False}
for name, pid in (("outsider", S["outsider_pid"]), ("logged-out", None)):
    edit("remove-" + name, "g3", pid, assignment=remove)
    edit("restore-" + name, "g1", pid, sql=f"UPDATE assignments SET workflow_state='deleted' WHERE id={S['g1_asg']}",
         assignment={"pointsPossible": 7})
    ann = next(c for c in CASES if c[0] == "graded-ann")
    CASES.append(("graded-ann-" + name, *ann[1:4], pid, *ann[5:]))
edit("restore-detached", "g1", sql=f"UPDATE discussion_topics SET assignment_id=NULL WHERE id={S['g1']};"
     f"UPDATE assignments SET workflow_state='deleted' WHERE id={S['g1_asg']}", assignment={"pointsPossible": 8})
edit("remove-overrides", "g6", assignment=remove)
edit("remove-rubric-submitted", "g3", assignment=remove)
edit("remove-group-move", "g1", assignment=dict(remove, assignmentGroupId=str(S["other_group"])))
edit("remove-reviews", "g1", assignment=dict(remove, peerReviews={"enabled": True, "count": 2}))
edit("remove-checkpoint", "g2", assignment=remove)
edit("disable-checkpoint", "g2", setCheckpoints=False, assignment={"pointsPossible": 10})
edit("keep-checkpoint", "g2", assignment={"importantDates": True})
edit("child-graded", "child", assignment=remove, message="Edited child")
edit("parent-clear", "g4", groupCategoryId=None)
edit("old-children", "g4", sql=f"UPDATE discussion_topics SET group_category_id=NULL WHERE id={S['g4']}", title="Edited")
edit("group-notify", "gtopic", sql=f"UPDATE discussion_topics SET type='Announcement' WHERE id={S['gtopic']}",
     notifyUsers=True, message="Edited")
edit("group-grade", "gtopic", assignment={"pointsPossible": 5})
edit("convert-delete", "g1", setCheckpoints=False, assignment={"forCheckpoints": True},
     checkpoints=[{"checkpointLabel": label, "dates": [{"type": "everyone", "dueAt": None}],
                   "pointsPossible": 5, "repliesRequired": 1} for label in ("reply_to_topic", "reply_to_entry")])
for name, pid in (("member", S["student_pid"]), ("author", S["teacher_pid"])):
    edit("account-group-" + name, "gtopic", pid, sql=f"UPDATE groups SET context_type='Account', context_id=root_account_id WHERE id={S['group_id']}",
         message="Edited in account group")
edit("remove-checkpoint-reply", "g5", assignment=remove)
edit("disable-checkpoint-reply", "g5", setCheckpoints=False)
