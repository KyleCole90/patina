# frozen_string_literal: true

require "json"

ts = Time.now.to_i
root = Account.default
root.name = "Spec Root"
root.settings = {}
root.save!
root.enable_feature!(:password_complexity)
root.enable_feature!(:microsoft_group_enrollments_syncing)

sub = root.sub_accounts.where(name: "Spec Sub").first_or_initialize
sub.settings = {}
sub.save!

def mk_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email)
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = mk_user(root, "Admin", "w10_api_admin_#{ts}@example.com")
root.account_users.create!(user: admin)
student, student_p = mk_user(root, "Student", "w10_api_student_#{ts}@example.com")

puts JSON.generate(
  accounts: { root: root.id, sub: sub.id },
  users: {
    admin: { id: admin.id, pseudonym: admin_p.id },
    student: { id: student.id, pseudonym: student_p.id }
  }
)
