# frozen_string_literal: true
# Gate 1 fixtures for the notification preferences errors: two identical
# users, one per server, plus an outsider's channel.
require "json"
tag = "w17np_#{Time.now.to_i}_#{rand(100_000)}"
[["Submission Comment1", "Submission Comment"]].each do |name, cat|
  Notification.find_by(name:) || Notification.create!(name:, category: cat)
end
other = User.create!(name: "NP other")
other_cc = other.communication_channels.create!(path: "#{tag}_other@example.com", path_type: "email", workflow_state: "active")
out = { "account_id" => Account.default.id, "other_cc" => other_cc.id }
%w[rails rust].each do |side|
  u = User.create!(name: "NP #{side}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{side}@example.com", account: Account.default)
  email = u.communication_channels.create!(path: "#{tag}_#{side}@example.com", path_type: "email", workflow_state: "active")
  out[side] = { "uid" => u.id, "pid" => p.id, "email" => email.id }
end
puts JSON.generate(out)
