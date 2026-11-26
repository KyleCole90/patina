# frozen_string_literal: true

require "json"

ts = Time.now.to_i
root = Account.default
root.name = "Impact Root"
root.settings = {}
root.save!

root_consortium = Account.create!(name: "Consortium Root #{ts}", settings: { impact_account_type: "consortium" })
sub_default = root.sub_accounts.create!(name: "Sub Default #{ts}")
sub_impact = root.sub_accounts.create!(name: "Sub Impact #{ts}", settings: { impact_account_type: "subaccount" })

site_admin = Account.site_admin

def mk_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email, password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p]
end

sa_user, sa_p = mk_user(root, "Site Admin", "w10_sa_#{ts}@example.com")
site_admin.account_users.create!(user: sa_user)
root.account_users.create!(user: sa_user)

acct_admin, aa_p = mk_user(root, "Root Admin", "w10_admin_#{ts}@example.com")
root.account_users.create!(user: acct_admin)

student, st_p = mk_user(root, "Student", "w10_student_#{ts}@example.com")

puts JSON.generate(
  accounts: {
    root: root.id,
    root_consortium: root_consortium.id,
    sub_default: sub_default.id,
    sub_impact: sub_impact.id
  },
  users: {
    site_admin: { id: sa_user.id, pseudonym: sa_p.id },
    root_admin: { id: acct_admin.id, pseudonym: aa_p.id },
    student: { id: student.id, pseudonym: st_p.id }
  }
)
