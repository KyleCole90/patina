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

sa = Account.site_admin
root = Account.default
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root)]
end
full, pf = mk.call("Full Admin")
sa.account_users.create!(user: full)
lim, pl = mk.call("Limited Admin")
role = sa.roles.create!(name: "DevKeysOnly", base_role_type: "AccountMembership")
sa.role_overrides.create!(role:, permission: "manage_developer_keys", enabled: true)
sa.role_overrides.create!(role:, permission: "modify_site_admin_developer_keys", enabled: false)
sa.account_users.create!(user: lim, role:)
sa.enable_feature!(:modify_site_admin_developer_keys_permission)
rootadm, pr = mk.call("Root Admin")
root.account_users.create!(user: rootadm)
puts({ sa: sa.id, root: root.id, full: pf.id, lim: pl.id, rootadm: pr.id, u_full: full.id, u_lim: lim.id, u_root: rootadm.id }.to_json)
