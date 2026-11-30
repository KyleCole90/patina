# frozen_string_literal: true
# Wave 14 brand-theme mfe gate setup: cfg_setup.rb plus the microfrontend
# override Setting on and a course the student is in.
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
own = BrandConfig.for(variables: { "ic-brand-primary" => "#2a6496" })
own.save!
root.brand_config_md5 = own.md5 if ENV["BRAND_ROOT"] == "1"
root.save!
starter = BrandConfig.for(variables: { "ic-brand-global-nav-bgd" => "#123456" })
starter.save!
shared = root.shared_brand_configs.create!(name: "Shared One", brand_config_md5: starter.md5)
sub = root.sub_accounts.create!(name: "Sub Acct")
admin = User.create!(name: "Ad Min", workflow_state: "registered")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
root.account_users.create!(user: admin)
stu = User.create!(name: "Stu Dent", workflow_state: "registered")
ps = stu.pseudonyms.create!(unique_id: "stu@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
Setting.set("allow_microfrontend_release_tag_override", "true")
course = Course.create!(name: "Mfe Course", account: root, workflow_state: "available")
course.enroll_student(stu, enrollment_state: "active")
puts({ course: course.id, account_id: root.id, sub: sub.id, admin: pa.id, stu: ps.id, own: own.md5, starter: starter.md5, shared: shared.id }.to_json)
