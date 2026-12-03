# frozen_string_literal: true
# auth-a gate 1 fixtures: a user with a channel, an outsider, an account admin.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16AA #{name}")
  u.register!
  u.communication_channels.email.create!(path: "w16aa_#{name.downcase}_#{tag}@example.com").confirm!
  u.access_tokens.create!(purpose: "w16aa")
  [u, u.pseudonyms.create!(unique_id: "w16aa_#{name.downcase}_#{tag}", account: root)]
end
user, up = mk.call("User")
_outsider, op = mk.call("Outsider")
admin, ap = mk.call("Admin")
root.account_users.create!(user: admin)
File.write(ARGV[0], JSON.generate({ user_pid: up.id, outsider_pid: op.id, admin_pid: ap.id, user_id: user.id }))
