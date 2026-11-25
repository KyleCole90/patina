require "json"

root = Account.default
root.settings[:enable_profiles] = true
root.save!

sub = root.sub_accounts.where(name: "Gate1 SubAccount").first_or_create!(root_account: root)

# Ensure active Canvas auth provider + dummy LDAP provider with secret password
if root.authentication_providers.active.where(auth_type: "canvas").none?
  root.authentication_providers.create!(auth_type: "canvas", workflow_state: "active")
end
ldap = root.authentication_providers.where(auth_type: "ldap").first_or_initialize
ldap.assign_attributes(
  workflow_state: "active",
  auth_host: "ldap.example.test",
  auth_port: 389,
  auth_base: "dc=example,dc=test",
  auth_username: "cn=bind,dc=example,dc=test",
  auth_password: "super-secret-ldap-pw",
  auth_filter: "(uid={{login}})"
)
ldap.save!

def ensure_user(root, email, name, password)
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
  u.preferences[:custom_colors] = { "course_1" => "#112233" }
  u.save!
  tok = u.access_tokens.create!(purpose: "gate1", developer_key: DeveloperKey.default)
  { "id" => u.id, "email" => email, "password" => password, "token" => tok.full_token }
end

admin_info = ensure_user(root, "w5-gate1-admin@example.com", "Gate1 Admin", "Password123!")
admin = User.find(admin_info["id"])
root.account_users.where(user: admin, workflow_state: "active").first_or_create!(role: Role.get_built_in_role("AccountAdmin", root_account_id: root.id))

teacher_info = ensure_user(root, "w5-gate1-teacher@example.com", "Gate1 Teacher", "Password123!")
teacher = User.find(teacher_info["id"])

student_info = ensure_user(root, "w5-gate1-student@example.com", "Gate1 Student", "Password123!")
student = User.find(student_info["id"])

course = root.courses.where(name: "Bio 101 Gate1").first_or_create!(root_account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

dk = DeveloperKey.where(name: "Gate1 OAuth Key").first_or_create!(
  account: root,
  redirect_uris: ["https://oauth.example.test/cb"],
  workflow_state: "active"
)
dk.developer_key_account_bindings.where(account: root).first_or_create!.update!(workflow_state: "on")

out = {
  "host" => "www.example.com",
  "root_id" => root.id,
  "sub_id" => sub.id,
  "course_id" => course.id,
  "dev_key_id" => dk.global_id.to_s,
  "admin" => admin_info,
  "teacher" => teacher_info,
  "student" => student_info,
}
puts "GATE1_JSON:" + out.to_json
