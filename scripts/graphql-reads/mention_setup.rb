# frozen_string_literal: true

# Gate 1 fixture for GetMentionableUsers: a course topic, a teacher, students.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 MU #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_mu_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("Alpha")
mk.call("Outsider") => [_o, op]
course = Course.create!(name: "W12 MU #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
topic = course.discussion_topics.create!(title: "T", message: "m", user: teacher)
anon = course.discussion_topics.create!(title: "A", message: "m", user: teacher, anonymous_state: "full_anonymity")
File.write(ARGV[0], JSON.generate({ topic: topic.id, anon: anon.id, teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id }))
