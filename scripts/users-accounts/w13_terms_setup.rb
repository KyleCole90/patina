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
admin = User.create!(name: "Admin")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
root.account_users.create!(user: admin)
student = User.create!(name: "Stu")
ps = student.pseudonyms.create!(unique_id: "stu@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
t1 = root.enrollment_terms.create!(name: "T1", start_at: "2011-07-01", end_at: "2011-07-31")
t2 = root.enrollment_terms.create!(name: "T2")
puts({account_id: root.id, t1: t1.id, t2: t2.id, admin: pa.id, student: ps.id}.to_json)
