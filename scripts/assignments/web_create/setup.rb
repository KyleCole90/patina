# frozen_string_literal: true
require "json"

account = Account.default
course = Course.create!(name: "Web Create Parity", account: account)
course.offer!
ag = course.assignment_groups.create!(name: "Default Group")

teacher = User.create!(name: "WC Teacher", short_name: "WC Teacher")
teacher.pseudonyms.create!(unique_id: "wc_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "WC Student", short_name: "WC Student")
student.pseudonyms.create!(unique_id: "wc_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

fixtures = {
  course_id: course.id,
  assignment_group_id: ag.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
}
puts "WC_FIXTURES=#{fixtures.to_json}"
