# frozen_string_literal: true
# Avatar report/remove on users created without a name ("User").
require_relative "_reset"
root = Account.default
root.allowed_services = "+avatars"
root.settings[:avatars] = "enabled_pending"
root.save!
course = Course.create!(name: "Avatar Course", account: root, workflow_state: "available")
teacher = User.create!(name: "Teacher One", workflow_state: "registered")
tp = teacher.pseudonyms.create!(account: root, unique_id: "teacher@example.com")
course.enroll_teacher(teacher, enrollment_state: "active")
student = User.create!(name: "Student One", workflow_state: "registered")
sp = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
course.enroll_student(student, enrollment_state: "active")
targets = (1..4).map do
  u = User.create!
  u.avatar_state = "submitted"
  u.save!
  course.enroll_student(u, enrollment_state: "active")
  u.id
end
# name "User" whose short_name differs: still falls back in Rust
odd = User.create!(name: "User", short_name: "Shorty")
odd.update_columns(avatar_state: "submitted")
course.enroll_student(odd, enrollment_state: "active")
# name "User" with an email address: Rails renames it to the address
mail = User.create!
mail.communication_channels.create!(path: "mail@example.com", path_type: "email")
mail.update_columns(avatar_state: "submitted")
course.enroll_student(mail, enrollment_state: "active")
puts({ teacher: tp.id, student: sp.id, targets:, odd: odd.id, mail: mail.id }.to_json)
