# frozen_string_literal: true
require "json"

account = Account.default
account.enable_feature!(:discussion_checkpoints)

course = Course.create!(name: "Discussion SubAsg Parity", account: account)
course.offer!

teacher = User.create!(name: "DSA Teacher", short_name: "DSA Teacher")
teacher.pseudonyms.create!(unique_id: "dsa_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "DSA Student", short_name: "DSA Student")
student.pseudonyms.create!(unique_id: "dsa_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

outsider = User.create!(name: "DSA Outsider", short_name: "DSA Outsider")
outsider.pseudonyms.create!(unique_id: "dsa_outsider_#{Process.pid}@example.com", account: account)

topic = DiscussionTopic.create_graded_topic!(
  course: course,
  title: "Checkpoint Discussion",
)
topic.update!(message: "Discuss carefully")
topic.assignment.update!(workflow_state: "published", points_possible: 15)

Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic,
  checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: Time.utc(2026, 3, 10, 23, 59, 59) }],
  points_possible: 5,
  replies_required: 2,
)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic,
  checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: Time.utc(2026, 3, 12, 23, 59, 59) }],
  points_possible: 10,
  replies_required: 2,
)

# Past-due topic for missing_submissions
topic_past = DiscussionTopic.create_graded_topic!(
  course: course,
  title: "Past Checkpoint Discussion",
)
topic_past.update!(message: "Overdue discussion")
topic_past.assignment.update!(workflow_state: "published", points_possible: 10)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic_past,
  checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: Time.utc(2026, 2, 1, 23, 59, 59) }],
  points_possible: 5,
  replies_required: 3,
)
Checkpoints::DiscussionCheckpointCreatorService.call(
  discussion_topic: topic_past,
  checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: Time.utc(2026, 2, 2, 23, 59, 59) }],
  points_possible: 5,
  replies_required: 3,
)

fixtures = {
  course_id: course.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
  outsider: outsider.pseudonym.id,
}
puts "DSA_FIXTURES=#{fixtures.to_json}"
