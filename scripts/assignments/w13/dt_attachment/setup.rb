# frozen_string_literal: true
# Twin courses with a graded discussion topic that has a file attachment
# (assignment_json include discussion_topic -> topic attachments).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DTA Teacher")
teacher.pseudonyms.create!(unique_id: "dta_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "DTA Student")
student.pseudonyms.create!(unique_id: "dta_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DTA", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  att = course.attachments.create!(uploaded_data: StringIO.new("hello file"), filename: "notes.txt", display_name: "notes.txt")
  asg = course.assignments.create!(title: "Graded DTA", points_possible: 10)
  topic = course.discussion_topics.create!(title: "Graded DTA", message: "<p>hi</p>", assignment: asg, user: teacher)
  topic.update!(attachment: att)
  out[side] = { course: course.id, topic: topic.id, asg: asg.id, att: att.id, teacher: teacher.pseudonym.id,
                student: student.pseudonym.id, group: asg.assignment_group_id, section: course.default_section.id, folder: att.folder_id, teacher_user: teacher.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
