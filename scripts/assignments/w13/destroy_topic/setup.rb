# frozen_string_literal: true
# Twin courses: DELETE /api/v1/courses/:id/assignments/:id of a graded discussion's assignment.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DTP Teacher")
teacher.pseudonyms.create!(unique_id: "dtp_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "DTP Student")
student.pseudonyms.create!(unique_id: "dtp_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DTP", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  asg = course.assignments.create!(title: "Graded DTP", points_possible: 10, due_at: 2.days.from_now.change(min: 0, sec: 0))
  topic = course.discussion_topics.create!(title: "Graded DTP", message: "<p>hi</p>", assignment: asg, user: teacher)
  topic.publish! if topic.respond_to?(:publish!) && !topic.published?
  plain = course.discussion_topics.create!(title: "Other", message: "x", user: teacher)
  out[side] = { course: course.id, asg: asg.reload.id, topic: topic.id, plain: plain.id, group: asg.assignment_group_id,
                teacher: teacher.pseudonym.id, student: student.pseudonym.id, teacher_user: teacher.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
