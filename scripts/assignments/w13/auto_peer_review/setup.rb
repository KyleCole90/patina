# frozen_string_literal: true
# Twin courses for the automatic peer review job a create or update schedules.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "APR Teacher")
teacher.pseudonyms.create!(unique_id: "apr_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "APR Student")
student.pseudonyms.create!(unique_id: "apr_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "APR", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  existing = course.assignments.create!(title: "APR Existing", points_possible: 5, submission_types: "online_text_entry",
                                        due_at: Time.zone.parse("2031-03-04T05:00:00Z"), workflow_state: "published")
  out[side] = { course: course.id, existing: existing.id, group: existing.assignment_group_id, teacher: teacher.pseudonym.id,
                teacher_user: teacher.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
