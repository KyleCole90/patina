# frozen_string_literal: true
# Twin courses: create, update, resend, batch update and destroy assignment
# overrides through the API (simply_versioned keep: 10 on AssignmentOverride).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "OV Teacher")
teacher.pseudonyms.create!(unique_id: "ov_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "OV Student")
student.pseudonyms.create!(unique_id: "ov_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "OV", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  sec = course.course_sections.create!(name: "S2")
  asg = course.assignments.create!(title: "OV asg", points_possible: 5)
  sec3 = course.course_sections.create!(name: "S3")
  ov_u = asg.assignment_overrides.create!(set: course.default_section, due_at: Time.utc(2031, 1, 2, 3, 4, 5))
  ov_d = asg.assignment_overrides.create!(set: sec3, due_at: Time.utc(2031, 1, 2, 3, 4, 5))
  out[side] = { course: course.id, asg: asg.id, sec: sec.id, sec3: sec3.id, sec0: course.default_section.id, ov_u: ov_u.id, ov_d: ov_d.id,
                teacher: teacher.pseudonym.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
