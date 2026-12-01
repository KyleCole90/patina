# frozen_string_literal: true
# Twin courses: a student's first entry on a graded topic through GraphQL
# CreateDiscussionEntry while a Notification row exists. submit_homework falls
# back then; it used to do so after the entry was written, so Rails wrote a
# second entry. verify.rb deletes the Notification again.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
Notification.create!(name: "W15 Audit Probe #{tag}", category: "TestImmediately")
teacher = User.create!(name: "GE Teacher")
teacher.pseudonyms.create!(unique_id: "ge_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "GE Student")
student.pseudonyms.create!(unique_id: "ge_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "GE", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  asg = course.assignments.create!(title: "GE graded", points_possible: 5, submission_types: "discussion_topic")
  topic = asg.discussion_topic
  out[side] = { course: course.id, topic: topic.id, asg: asg.id, student: student.pseudonym.id, tag: }
end
puts "FIXTURES=" + JSON.generate(out)
