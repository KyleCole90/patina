# frozen_string_literal: true
# Setup for wave 10 Gate 1: GET /profile/settings parity diff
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
admin = User.create!(name: "Root Admin", workflow_state: "registered")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
student = User.create!(name: "Stu", workflow_state: "registered")
student_p = student.pseudonyms.create!(account: root, unique_id: "stu@example.com")
t1 = User.create!(name: "Target One"); au1 = root.account_users.create!(user: t1)
t2 = User.create!(name: "Target Two"); au2 = root.account_users.create!(user: t2)
puts({ pseudonyms: { admin: admin_p.id, student: student_p.id }, root: root.id, au: [au1.id, au2.id], users: [t1.id, t2.id] }.to_json)
