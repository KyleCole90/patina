# frozen_string_literal: true
# Gate 1 fixtures for the notification preferences operations: two
# identical users, one per server.
require "json"
tag = "w16np_#{Time.now.to_i}_#{rand(100_000)}"
[["DiscussionEntry", "DiscussionEntry"], ["Conversation Message", "Conversation Message"],
 ["GradingStuff1", "Grading"], ["Submission Comment1", "Submission Comment"]].each do |name, cat|
  Notification.find_by(name:) || Notification.create!(name:, category: cat)
end
sub = Notification.find_by(name: "Submission Comment1")
out = {}
%w[rails rust].each do |side|
  u = User.create!(name: "NP #{side}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{side}@example.com", account: Account.default)
  email = u.communication_channels.create!(path: "#{tag}_#{side}@example.com", path_type: "email", workflow_state: "active")
  u.communication_channels.create!(path: "8015550000@vtext.com", path_type: "sms", workflow_state: "active")
  push = u.communication_channels.create!(path: "push_#{side}", path_type: "push", workflow_state: "active")
  NotificationPolicy.find_or_initialize_by(communication_channel: email, notification: sub).update!(frequency: "daily")
  NotificationPolicyOverride.create!(communication_channel: email, notification: sub, context: Account.default, frequency: "weekly")
  d = User.create!(name: "NP dangling #{side}")
  dp = d.pseudonyms.create!(unique_id: "#{tag}_d_#{side}@example.com", account: Account.default)
  dcc = d.communication_channels.create!(path: "#{tag}_d_#{side}@example.com", path_type: "email", workflow_state: "active")
  gone = Notification.create!(name: "#{tag} gone #{side}", category: "Other")
  NotificationPolicy.create!(communication_channel: dcc, notification: gone, frequency: "daily")
  Notification.where(id: gone.id).delete_all
  out[side] = { "uid" => u.id, "pid" => p.id, "email" => email.id, "push" => push.id, "duid" => d.id, "dpid" => dp.id }
end
out["account_id"] = Account.default.id
puts JSON.generate(out)
