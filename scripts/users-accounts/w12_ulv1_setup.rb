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
mk = lambda do |name, login|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: login)
  [u, p]
end
admin, admin_p = mk.call("Ad Min", "admin@example.com")
root.account_users.create!(user: admin)
teacher, teacher_p = mk.call("Tea Cher", "teacher@example.com")
alice, _ = mk.call("Alice A", "alice@example.com")
alice.communication_channels.create!(path: "alice@example.com", path_type: "email").confirm!
bob, _ = mk.call("Bob B", "bobby")
bob.communication_channels.create!(path: "Bob@Example.com", path_type: "email").confirm!
carol, carol_p = mk.call("Carol C", "carol")
carol_p.update!(sis_user_id: "SIS-C")
sub = root.sub_accounts.create!(name: "Sub One")
role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
users = { admin: admin.id, teacher: teacher.id, alice: alice.id, bob: bob.id, carol: carol.id }
puts({ pseudonyms: { admin: admin_p.id, teacher: teacher_p.id }, root: root.id, sub: sub.id, role: role.id, users: }.to_json)
