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
admin = User.create!(name: "Root Admin")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
custom = root.roles.build(name: "CustomAdmin"); custom.base_role_type = "AccountMembership"; custom.save!
root.role_overrides.create!(permission: "manage_courses_admin", role: custom, enabled: true)
target = User.create!(name: "New Admin")
target.pseudonyms.create!(account: root, unique_id: "new@example.com")
held = User.create!(name: "Held Admin")
held.pseudonyms.create!(account: root, unique_id: "held@example.com")
root.account_users.create!(user: held, role: custom)
limited = User.create!(name: "Limited Admin")
limited_p = limited.pseudonyms.create!(account: root, unique_id: "limited@example.com")
lrole = root.roles.build(name: "Limited"); lrole.base_role_type = "AccountMembership"; lrole.save!
root.role_overrides.create!(permission: "manage_account_memberships", role: lrole, enabled: true)
root.account_users.create!(user: limited, role: lrole)
puts({ pseudonyms: { admin: admin_p.id, limited: limited_p.id }, root: root.id, custom: custom.id,
       target: target.id, held: held.id }.to_json)
