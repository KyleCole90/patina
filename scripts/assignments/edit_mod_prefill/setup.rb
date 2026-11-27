# frozen_string_literal: true
require "json"

account = Account.default
course = Course.create!(name: "Edit Mod Prefill Parity", account: account)
course.offer!
sec1 = course.course_sections.create!(name: "Section A")
ag1 = course.assignment_groups.create!(name: "Assignments")
ag2 = course.assignment_groups.create!(name: "Essays")

teacher = User.create!(name: "EMP Teacher", short_name: "EMP Teacher")
teacher.pseudonyms.create!(unique_id: "emp_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "EMP Student", short_name: "EMP Student")
student.pseudonyms.create!(unique_id: "emp_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active", course_section: sec1)

outsider = User.create!(name: "EMP Outsider", short_name: "EMP Outsider")
outsider.pseudonyms.create!(unique_id: "emp_outsider_#{Process.pid}@example.com", account: account)

asg = course.assignments.create!(
  title: "Module Override Essay",
  assignment_group: ag1,
  points_possible: 20,
  submission_types: "online_text_entry",
  workflow_state: "published",
)

mod = course.context_modules.create!(name: "Week 1 Module")
mod.add_item(type: "assignment", id: asg.id)
mod.assignment_overrides.create!(
  set_type: "CourseSection",
  set_id: sec1.id,
  title: sec1.name,
)
adhoc = mod.assignment_overrides.create!(
  set_type: "ADHOC",
  title: "1 student",
)
adhoc.assignment_override_students.create!(user: student)

fixtures = {
  course_id: course.id,
  asg_id: asg.id,
  ag2_id: ag2.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
  outsider: outsider.pseudonym.id,
}
puts "EMP_FIXTURES=#{fixtures.to_json}"
