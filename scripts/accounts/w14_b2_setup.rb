# frozen_string_literal: true
# w14 batch 2: accounts#settings announcements pagination, provision,
# and the Slack API key (accounts#update encrypts, settings masks).
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
root = Account.default
admin, pa = w14_user(root, "Ad Min")
root.account_users.create!(user: admin)
stu, ps = w14_user(root, "Stu Dent")
Account.site_admin.enable_feature!(:slack_notifications)
root.settings[:provision] = { "lti" => "lti url" }
root.save!
11.times do |i|
  root.announcements.create!(subject: "Ann #{i}", message: "Body #{i}", user: admin,
                             start_at: Time.utc(2030, 1, 1) + i.days, end_at: Time.utc(2030, 2, 1),
                             created_at: Time.utc(2025, 1, 1) + i.hours)
end
sub = root.sub_accounts.create!(name: "Sub")
puts({ account_id: root.id, sub: sub.id, admin: pa.id, stu: ps.id, u_admin: admin.id, u_stu: stu.id }.merge(w14_more_ids).to_json)
