# Seeds canvas_test_$SLOT: a checkpointed graded discussion, graded and
# ungraded students, for submissions#show on a checkpoints parent. Prints one JSON line.
require "json"
root = Account.default
root.enable_feature!(:discussion_checkpoints)
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Stu One", tag)
s2, t2 = mk(root, "Stu Two", tag)
course = root.courses.create!(name: "CP #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
topic = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed #{tag}", user: teacher)
topic.create_checkpoints(reply_to_topic_points: 10, reply_to_entry_points: 5, reply_to_entry_required_count: 2)
entry = topic.discussion_entries.create!(user: teacher, message: "teacher reply")
topic.discussion_entries.create!(user: s1, message: "student reply")
2.times { topic.discussion_entries.create!(user: s1, message: "reply to entry", root_entry_id: entry.id, parent_id: entry.id) }
topic.reply_to_topic_checkpoint.grade_student(s1, grade: 8, grader: teacher)
topic.reply_to_entry_checkpoint.grade_student(s1, grade: 4, grader: teacher)
puts({ course: course.id, a: topic.assignment.id, s1: s1.id, s2: s2.id, teacher: tt, t1:, t2: }.to_json)
