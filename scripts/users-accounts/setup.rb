require "json"

root = Account.default
root.settings = { enable_profiles: true }
root.save!
Account.where(id: root.id).update_all(default_time_zone: nil)
TermsOfService.where(account_id: root.id).update_all(passive: true)

sub = root.sub_accounts.where(name: "W6 Gate1 SubAccount").first_or_create!(root_account: root)

if root.authentication_providers.active.where(auth_type: "canvas").none?
  root.authentication_providers.create!(auth_type: "canvas", workflow_state: "active")
end

def ensure_user(root, email, name, password, with_token: true)
  p = Pseudonym.where(unique_id: email).first
  if p&.user
    u = p.user
  else
    u = User.create!(name: name, short_name: name, sortable_name: name, workflow_state: "registered")
    u.pseudonyms.create!(
      account: root,
      unique_id: email,
      password: password,
      password_confirmation: password,
      workflow_state: "active"
    )
    u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  end
  u.save!
  User.where(id: u.id).update_all(time_zone: nil, locale: nil, pronouns: nil)
  if with_token
    tok = u.access_tokens.create!(purpose: "w6-gate1", developer_key: DeveloperKey.default)
    { "id" => u.id, "email" => email, "password" => password, "token" => tok.full_token }
  else
    u.access_tokens.delete_all
    { "id" => u.id, "email" => email, "password" => password }
  end
end

admin_info = ensure_user(root, "w6-gate1-admin@example.com", "W6 Admin", "Password123!")
admin = User.find(admin_info["id"])
root.account_users.where(user: admin, workflow_state: "active").first_or_create!(
  role: Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
)

teacher_info = ensure_user(root, "w6-gate1-teacher@example.com", "W6 Teacher", "Password123!")
teacher = User.find(teacher_info["id"])

student_info = ensure_user(root, "w6-gate1-student@example.com", "W6 Student", "Password123!")
student = User.find(student_info["id"])

plain_info = ensure_user(root, "w6-gate1-plain@example.com", "W6 Plain", "Password123!", with_token: false)
plain = User.find(plain_info["id"])

course = root.courses.where(name: "W6 Bio 101").first_or_create!(root_account: root, workflow_state: "available")
course.update_columns(start_at: Time.utc(2026, 1, 15, 14, 30, 0), conclude_at: Time.utc(2026, 5, 1, 0, 0, 0))
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(plain, enrollment_state: "active")

chem = root.courses.where(name: "W8 Dateless_Chem").first_or_create!(root_account: root, workflow_state: "available", course_code: "W8CHEM")
chem.update_columns(start_at: nil, conclude_at: nil)

out = {
  "host" => "www.example.com",
  "root_id" => root.id,
  "sub_id" => sub.id,
  "course_id" => course.id,
  "admin" => admin_info,
  "teacher" => teacher_info,
  "student" => student_info,
  "plain" => plain_info,
}
puts "GATE1_JSON:" + out.to_json
