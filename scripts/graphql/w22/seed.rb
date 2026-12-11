# frozen_string_literal: true
# w22 graphql gate 1 fixtures: graded topics whose assignment dates differ
# from the topic's (UpdateDiscussionTopic), in a course with its own zone.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W22 #{name}")
  [u, u.pseudonyms.create!(unique_id: "w22_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
_outsider, op = mk.call("Outsider")
course = Course.create!(name: "W22 #{tag}", account: root, workflow_state: "available", time_zone: "America/Denver")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
group = course.assignment_groups.create!(name: "w22 group")
graded = lambda do |n|
  a = course.assignments.create!(name: "W22 a#{n}", points_possible: 10, assignment_group: group, only_visible_to_overrides: false)
  course.discussion_topics.create!(user: teacher, title: "W22 topic #{n}", message: "m#{n}", discussion_type: "threaded", assignment: a)
end
out = { teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id, course: course.id, group: group.id, student_id: student.id }
(1..6).each { |n| out["g#{n}"] = graded.call(n).id }
out["g1_asg"] = DiscussionTopic.find(out["g1"]).assignment_id
DiscussionTopic.find(out["g1"]).assignment.update!(due_at: "2024-04-06T00:00:00Z", unlock_at: "2024-04-05T00:00:00Z", lock_at: "2024-04-07T00:00:00Z")
t5 = DiscussionTopic.find(out["g5"])
t5.update!(lock_at: "2027-03-03T12:00:00Z")
out["u1"] = course.discussion_topics.create!(user: teacher, title: "W22 ungraded", message: "u", discussion_type: "threaded").id
File.write(ARGV[0], JSON.generate(out))
