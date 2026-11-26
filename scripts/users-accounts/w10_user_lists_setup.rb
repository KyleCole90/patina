# frozen_string_literal: true

require "json"

ts = Time.now.to_i
root = Account.default
root.name = "UL Root"
root.save!
Account.site_admin

course = root.courses.create!(name: "UL Course #{ts}", workflow_state: "available")

def mk_user(root, name, email, sis: nil)
  u = User.create!(name: name, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email, sis_user_id: sis, password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = mk_user(root, "UL Admin", "w10_ul_admin_#{ts}@example.com")
root.account_users.create!(user: admin)
teacher, teacher_p = mk_user(root, "UL Teacher", "w10_ul_teacher_#{ts}@example.com")
course.enroll_teacher(teacher, enrollment_state: "active")
target_email = "w10_ul_target_#{ts}@example.com"
target_sis = "SIS-#{ts}"
target, _ = mk_user(root, "Target User", target_email, sis: target_sis)
student, student_p = mk_user(root, "UL Student", "w10_ul_student_#{ts}@example.com")
course.enroll_student(student, enrollment_state: "active")

puts JSON.generate(
  account_id: root.id,
  course_id: course.id,
  target_email: target_email,
  target_sis: target_sis,
  users: {
    admin: { id: admin.id, pseudonym: admin_p.id },
    teacher: { id: teacher.id, pseudonym: teacher_p.id },
    student: { id: student.id, pseudonym: student_p.id },
    target: { id: target.id }
  }
)
