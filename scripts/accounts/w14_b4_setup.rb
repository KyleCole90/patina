# frozen_string_literal: true
# w14 batch 4: lti/registrations#index (the Apps page) on a second root
# account, as apps_page_spec does, and on the default root.
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
root = Account.default
other = Account.create!(name: "Other Root")
admin, pa = w14_user(root, "Ad Min")
root.account_users.create!(user: admin)
other.account_users.create!(user: admin)
mon = Account.create!(name: "Monitor Root")
mon.account_users.create!(user: admin)
mon.enable_feature!(:lti_registrations_usage_data)
stu, ps = w14_user(root, "Stu Dent")
sub = root.sub_accounts.create!(name: "Sub")
puts({ account_id: root.id, other: other.id, mon: mon.id, sub: sub.id, admin: pa.id, stu: ps.id, u_admin: admin.id, u_stu: stu.id }.merge(w14_more_ids).to_json)
