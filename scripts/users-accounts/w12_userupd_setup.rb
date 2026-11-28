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
root.allowed_services = "+avatars"
root.save!
admin = User.create!(name: "Root Admin")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
mk = lambda do |name, state = "registered"|
  u = User.create!(name:, workflow_state: state)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.tr(' ', '_')}@example.com", path_type: "email", workflow_state: "active")
  [u, p]
end
s1, s1_p = mk.call("Student One")
s2, s2_p = mk.call("Student Two")
locked, _ = mk.call("Locked Lou")
pre, pre_p = mk.call("Pre Reg", "pre_registered")
locked.update_columns(avatar_state: "locked", avatar_image_url: "https://x.instructure.com/old.png", avatar_image_source: "external")
puts({ pseudonyms: { admin: admin_p.id, s1: s1_p.id, s2: s2_p.id, pre: pre_p.id }, users: { s1: s1.id, s2: s2.id, locked: locked.id } }.to_json)
