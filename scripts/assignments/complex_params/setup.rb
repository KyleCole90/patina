# frozen_string_literal: true
require "json"

account = Account.default
account.enable_feature!(:peer_review_allocation_and_grading)
course = Course.create!(name: "Complex Params Parity", account: account)
course.offer!
course.enable_feature!(:peer_review_allocation_and_grading)
ag = course.assignment_groups.create!(name: "Assignments")

teacher = User.create!(name: "CP Teacher", short_name: "CP Teacher")
teacher.pseudonyms.create!(unique_id: "cp_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "CP Student", short_name: "CP Student")
student.pseudonyms.create!(unique_id: "cp_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

asg_rails = course.assignments.create!(
  title: "CP Existing Rails",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published",
)
asg_rust = course.assignments.create!(
  title: "CP Existing Rust",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published",
)

fixtures = {
  course_id: course.id,
  ag_id: ag.id,
  asg_rails: asg_rails.id,
  asg_rust: asg_rust.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
}
puts "CP_FIXTURES=#{fixtures.to_json}"
