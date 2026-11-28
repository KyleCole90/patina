# frozen_string_literal: true
# Fixtures for the layout's immersive reader mount point on assignments#show and
# #syllabus. Turns the flag on for Account.default; teardown.rb turns it off.
require "json"

account = Account.default
account.enable_feature!(:immersive_reader_wiki_pages)
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "IR Teacher")
teacher.pseudonyms.create!(unique_id: "ir_t_#{tag}@example.com", account:)
student = User.create!(name: "IR Student")
student.pseudonyms.create!(unique_id: "ir_s_#{tag}@example.com", account:)
course = account.courses.create!(name: "IR Course", workflow_state: "available", syllabus_body: "Read the plan")
course.disable_feature!(:assignments_2_student)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "IR", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
puts "IR_FIXTURES=" + JSON.generate(teacher: teacher.pseudonym.id, student: student.pseudonym.id, course: course.id, asg: asg.id)
