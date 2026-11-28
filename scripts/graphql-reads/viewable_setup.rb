# frozen_string_literal: true

# Gate 1 fixture for ViewableSubmissionsQuery, like
# conversations_submission_comments_spec: a teacher in two courses, students
# with commented submissions.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 VS #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_vs_#{name.downcase.tr(' ', '_')}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp1 = mk.call("First Student")
s2, = mk.call("Second Student")
c1 = Course.create!(name: "W12 VS Course 1 #{tag}", account: root, workflow_state: "available")
c2 = Course.create!(name: "W12 VS Course 2 #{tag}", account: root, workflow_state: "available")
[c1, c2].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| c.enroll_student(s, enrollment_state: "active") }
end
mk_sub = lambda do |title, student, course|
  a = course.assignments.create!(title:, points_possible: 10)
  sub = a.find_or_create_submission(student)
  sub.submission_comments.create!(comment: "c1 #{title}", author: teacher)
  sleep 1.1
  sub.submission_comments.create!(comment: "c2 #{title}", author: student)
  sleep 1.1
  sub
end
mk_sub.call("assignment 1", s1, c1)
mk_sub.call("assignment 2", s2, c2)
File.write(ARGV[0], JSON.generate({ teacher_id: teacher.id, teacher_pid: tp.id, s1_id: s1.id, s1_pid: sp1.id,
                                    s2_id: s2.id, c1: c1.id }))
