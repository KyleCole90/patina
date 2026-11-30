# frozen_string_literal: true
# Setup for wave 14 registration: creation_pending users with a channel, as communication_channels_spec builds them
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
course = Course.create!(name: "C", account: Account.default) { |c| c.workflow_state = "available" }
s = User.create!(name: "Stu") { |u| u.workflow_state = "registered" }
ps = s.pseudonyms.create!(unique_id: "stu@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
course.enroll_student(s, enrollment_state: "active")
o = User.create!(name: "Other") { |u| u.workflow_state = "registered" }
puts({ stu: ps.id, su: s.id, other: o.id, course: course.id }.to_json)
