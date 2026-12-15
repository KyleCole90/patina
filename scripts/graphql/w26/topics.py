"""Use w22/probe.py on the w25 topic fixtures extended by w26/seed.rb."""
CASES = []
t, st, outside = (S[k + "_pid"] for k in ("teacher", "student", "outsider"))
ann, topic, sec = S["ann1"], S["u1"], S["section"]


def edit(label, tid=topic, pid=t, sql="", **fields):
    CASES.append((label, "ops_wave10.rs", "DOC_UPDATE_TOPIC_APOLLO",
                  dict(discussionTopicId=str(tid), **fields), pid, "w", sql))


def specific(tid):
    return (f"UPDATE discussion_topics SET is_section_specific=true WHERE id={tid};"
            "INSERT INTO discussion_topic_section_visibilities (discussion_topic_id,course_section_id,workflow_state,created_at,updated_at) "
            f"VALUES ({tid},{sec},'active',now(),now());")


for label, pid in [("teacher", t), ("denied", outside), ("out", None)]:
    edit("section-" + label, ann, pid, message="Updated announcement", specificSections=str(sec))
edit("section-all", ann, sql=specific(ann), message="All", specificSections="all")
edit("section-same", ann, sql=specific(ann), message="Same", specificSections=str(sec))
edit("section-notify", ann, message="Announcement", specificSections=str(sec), notifyUsers=True)
edit("section-missing", ann, specificSections="999999999")
edit("section-empty", ann, specificSections="")
edit("section-omitted", ann, sql=specific(ann), message="Announcement")
edit("section-topic", sql=specific(topic), message="Topic")
edit("section-clear", sql=specific(topic), ungradedDiscussionOverrides=[])
edit("delayed-ann", ann, sql=f"UPDATE discussion_topics SET workflow_state='post_delayed', delayed_post_at='2027-05-01' WHERE id={ann};", title="Later")
edit("deleted", sql=f"UPDATE discussion_topics SET workflow_state='deleted' WHERE id={topic};", message="Edited")
edit("child", S["gtopic"], sql=f"UPDATE discussion_topics SET root_topic_id={topic} WHERE id={S['gtopic']};", message="Child")
edit("linked", sql=f"UPDATE discussion_topics SET old_assignment_id={S['g1_asg']} WHERE id={topic};", message="Linked")
edit("dangling-course", sql=f"UPDATE discussion_topics SET context_id=999999999 WHERE id={topic};", message="No course")
edit("checkpoint-empty", S["g1"], setCheckpoints=False, assignment={"pointsPossible": 10})
edit("override-invalid", ungradedDiscussionOverrides=[{"courseSectionId": "99999999"}])
edit("override-unknown-user", ungradedDiscussionOverrides=[{"studentIds": ["99999999"]}])
edit("remove-changed", S["g1"], assignment={"setAssignment": False, "pointsPossible": 12})
edit("graded-publish", S["g1"], sql=f"UPDATE discussion_topics SET workflow_state='unpublished' WHERE id={S['g1']}; UPDATE assignments SET workflow_state='unpublished' WHERE id={S['g1_asg']};", published=True)
edit("attachment-publish", S["file_topic"], sql=f"UPDATE discussion_topics SET workflow_state='unpublished' WHERE id={S['file_topic']};", published=True)
scan = f"""
INSERT INTO progresses (context_type,context_id,tag,workflow_state,created_at,updated_at)
VALUES ('Course',{S['course']},'course_accessibility_scan','completed',now(),now());
INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at)
SELECT 'Account',a.id,f,'on',now(),now() FROM accounts a CROSS JOIN
unnest(ARRAY['a11y_checker','a11y_checker_ga1','accessibility_automatic_scanning','a11y_checker_additional_resources']) f
ON CONFLICT DO NOTHING;
"""
edit("scan", sql=scan, message="Scan")
edit("scan-ann", ann, sql=scan, message="Scan")
edit("scan-graded", S["g1"], sql=scan, message="No scan")
for label, pid in [("teacher", t), ("denied", outside), ("out", None)]:
    CASES.append(("scan-create-" + label, "ops_wave10.rs", "DOC_CREATE_TOPIC_APOLLO",
                  dict(contextId=str(S["course"]), contextType="Course", title="New", message="Scan me"), pid, "w", scan))
edit("category-deleted", sql=f"UPDATE group_categories SET deleted_at=now() WHERE id={S['gcat']};", groupCategoryId=str(S["gcat"]))
edit("category-other", sql=f"UPDATE group_categories SET context_id={S['locked_course']} WHERE id={S['gcat']};", groupCategoryId=str(S["gcat"]))
edit("remove-flags", S["g1"], assignment={"setAssignment": False, "importantDates": True, "gradingType": "percent", "postToSis": True})
