# frozen_string_literal: true
# Setup for Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
# AlertsController (account + course), and web AccountNotificationsController.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
bc = BrandConfig.for(variables: { "ic-brand-Login-logo" => "canvas-logo@2x.png", "ic-brand-primary" => "#2a6496" })
bc.save!
root.brand_config_md5 = bc.md5 if ENV["BRAND_ROOT"] != "0"
root.save!
preview = BrandConfig.for(variables: { "ic-brand-global-nav-bgd" => "#123456" })
preview.save!
admin = User.create!(name: "Ad Min", workflow_state: "registered")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
root.account_users.create!(user: admin)
stu = User.create!(name: "Stu Dent", workflow_state: "registered")
ps = stu.pseudonyms.create!(unique_id: "stu@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
course = Course.create!(name: "Brand Course", account: root, workflow_state: "available")
course.enroll_student(stu, enrollment_state: "active")
puts({ account_id: root.id, admin: pa.id, stu: ps.id, course: course.id, md5: bc.md5, preview: preview.md5 }.to_json)
