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
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
  [u, p]
end
parent, parent_p = mk.call("Parent Smith")
student, student_p = mk.call("Child Smith")
student2, _ = mk.call("Other Child")
admin, admin_p = mk.call("Root Admin")
root.account_users.create!(user: admin)
puts({ pseudonyms: { parent: parent_p.id, student: student_p.id, admin: admin_p.id },
       users: { parent: parent.id, student: student.id, student2: student2.id } }.to_json)
