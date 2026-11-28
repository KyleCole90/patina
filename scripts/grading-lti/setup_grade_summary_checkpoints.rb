# Runs under `rails runner` (test env) for http_diff_grade_summary_checkpoints.py.
# Sets up a course with a checkpointed graded discussion.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
root.enable_feature!(:discussion_checkpoints)
def mk_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
teacher, teacher_p = mk_user("teacher")
student, student_p = mk_user("student")
course = Course.create!(name: "CP Grades", course_code: "CP1", account: root, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
course.assignments.create!(title: "Plain", points_possible: 10, workflow_state: "published").grade_student(student, grade: 9, grader: teacher)
topic = course.discussion_topics.create!(title: "CP topic", user: teacher)
asg = course.assignments.build(submission_types: "discussion_topic", title: topic.title)
asg.infer_times
asg.saved_by = :discussion_topic
topic.assignment = asg
topic.save!
rtt = Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 1.day.ago }], points_possible: 5)
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 3.days.from_now }], points_possible: 7, replies_required: 2)
topic.reload.assignment.grade_student(student, grade: 4, grader: teacher, sub_assignment_tag: CheckpointLabels::REPLY_TO_TOPIC)
ScoreStatisticsGenerator.update_score_statistics(course.id)
puts({ root_id: root.id, course_id: course.id, student_id: student.id, teacher_p:, student_p: }.to_json)
