# frozen_string_literal: true
# Fixtures for the classic student #show sidebar grade under restrict_quantitative_data.
# Enables the feature on Account.default; teardown.rb turns it back off.
require "json"

account = Account.default
account.enable_feature!(:restrict_quantitative_data)
tag = "#{Process.pid}_#{rand(100_000)}"
student = User.create!(name: "RQD Student")
student.pseudonyms.create!(unique_id: "rqd_s_#{tag}@example.com", account:)
teacher = User.create!(name: "RQD Teacher")
teacher.pseudonyms.create!(unique_id: "rqd_t_#{tag}@example.com", account:)
course = account.courses.create!(name: "RQD Course", workflow_state: "available")
course.disable_feature!(:assignments_2_student)
course.settings = course.settings.merge(restrict_quantitative_data: true)
course.save!
course.enroll_student(student, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")
ids = { student: student.pseudonym.id, course: course.id }
[
  ["points", { points_possible: 10, grading_type: "points" }, "8"],
  ["percent", { points_possible: 10, grading_type: "percent" }, "57%"],
  ["letter", { points_possible: 10, grading_type: "letter_grade" }, "B-"],
  ["zero_letter", { points_possible: 0, grading_type: "letter_grade" }, "A"],
  ["zero_points", { points_possible: 0, grading_type: "points" }, "3"],
  ["pass_fail", { points_possible: 5, grading_type: "pass_fail" }, "complete"],
].each do |key, attrs, grade|
  a = course.assignments.create!(title: "RQD #{key}", submission_types: "online_text_entry", workflow_state: "published", **attrs)
  a.grade_student(student, grade:, grader: teacher)
  ids[key] = a.id
end
puts "RQD_FIXTURES=" + JSON.generate(ids)
