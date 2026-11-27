# frozen_string_literal: true
require "json"

root = Account.default
admin = User.create!(name: "W10 Unenroll Admin")
p_admin = admin.pseudonyms.create!(unique_id: "w10_un_admin_#{Time.now.to_i}@example.com", account: root)
root.account_users.create!(user: admin)

teacher = User.create!(name: "W10 Unenroll Teacher")
p_teacher = teacher.pseudonyms.create!(unique_id: "w10_un_t_#{Time.now.to_i}@example.com", account: root)

refused = User.create!(name: "W10 Unenroll Refused Student")
p_refused = refused.pseudonyms.create!(unique_id: "w10_un_r_#{Time.now.to_i}@example.com", account: root)

def mk_pair(root, teacher, refused, suffix)
  c = root.courses.create!(name: "W10 Unenroll #{suffix}")
  c.offer!
  c.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
  c.enroll_user(refused, "StudentEnrollment", enrollment_state: "active")

  s1 = User.create!(name: "Unenroll Target #{suffix}")
  e1 = c.enroll_user(s1, "StudentEnrollment", enrollment_state: "active")

  s2 = User.create!(name: "Conclude Target #{suffix}")
  e2 = c.enroll_user(s2, "StudentEnrollment", enrollment_state: "active")

  s3 = User.create!(name: "Unconclude Target #{suffix}")
  e3 = c.enroll_user(s3, "StudentEnrollment", enrollment_state: "active")
  e3.conclude

  { course_id: c.id, unenroll_id: e1.id, conclude_id: e2.id, unconclude_id: e3.id }
end

rails_pair = mk_pair(root, teacher, refused, "Rails")
rust_pair  = mk_pair(root, teacher, refused, "Rust")

puts JSON.generate({
  rails: rails_pair,
  rust: rust_pair,
  admin_pseudonym: p_admin.id,
  teacher_pseudonym: p_teacher.id,
  refused_pseudonym: p_refused.id,
})
