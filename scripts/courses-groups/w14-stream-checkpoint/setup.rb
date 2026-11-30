# frozen_string_literal: true
# Gate 1 fixtures for the activity stream with a discussion checkpoint
# submission (stream_items_api_spec): a course with discussion checkpoints,
# a graded checkpointed topic, a student graded and commented on the reply to
# topic checkpoint, plus a plain graded assignment submission.
require "json"
root = Account.default
root.enable_feature!(:discussion_checkpoints)
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "sc#{rand(10**9)}@example.com", account: root); u }
c = Course.create!(name: "Stream CP", account: root, workflow_state: "available")
t = mk.("SC Teacher"); s = mk.("SC Student")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
topic = DiscussionTopic.create_graded_topic!(course: c, title: "Checkpointed Discussion")
cp = Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
                                                          dates: [{ type: "everyone", due_at: 1.day.from_now }], points_possible: 5)
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
                                                     dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 5, replies_required: 2)
sub = cp.grade_student(s, { grade: "4", grader: t }).first
sub.workflow_state = "submitted"
sub.submission_comments.create!(comment: "Great work!", author: t)
sub.save!
plain = c.assignments.create!(title: "Plain", points_possible: 10, workflow_state: "published")
psub = plain.grade_student(s, { grade: "8", grader: t }).first
psub.submission_comments.create!(comment: "Nice", author: t)
puts JSON.generate(course: c.id, student: s.pseudonyms.first.id, parent: topic.assignment.id, checkpoint: cp.id)
