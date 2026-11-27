# frozen_string_literal: true
require "json"

root = Account.default
admin = User.create!(name: "W10 CopyPost Admin")
p_admin = admin.pseudonyms.create!(unique_id: "w10_cp_admin_#{Time.now.to_i}@example.com", account: root)
root.account_users.create!(user: admin)

student = User.create!(name: "W10 CopyPost Student")
p_student = student.pseudonyms.create!(unique_id: "w10_cp_st_#{Time.now.to_i}@example.com", account: root)

course = root.courses.create!(name: "W10 CopyPost Source", course_code: "CP101")
course.offer!
course.enroll_user(admin, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

puts JSON.generate({
  course_id: course.id,
  admin_pseudonym: p_admin.id,
  student_pseudonym: p_student.id,
})
