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
root.update_attribute(:allow_sis_import, true)
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")]
end
admin, pa = mk.call("Ad Min")
root.account_users.create!(user: admin)
lim, pl = mk.call("Lim Ited")
role = custom_account_role = root.roles.create!(name: "SisOnly", base_role_type: "AccountMembership")
root.role_overrides.create!(role:, permission: "manage_sis", enabled: true)
root.account_users.create!(user: lim, role:)
stu, ps = mk.call("Stu Dent")
sub = root.sub_accounts.create!(name: "Sub")
noimp = Account.create!(name: "NoImport")
a2 = Account.create!(name: "Second Root")
a2.update_attribute(:allow_sis_import, true)
a2.account_users.create!(user: admin)
b = a2.sis_batches.create!(workflow_state: "created", data: { import_type: "instructure_csv" }, options: { skip_deletes: false, update_sis_id_if_login_claimed: false })
a2.update_attribute(:current_sis_batch_id, b.id)
puts({ a2: a2.id, batch: b.id, account_id: root.id, sub: sub.id, admin: pa.id, lim: pl.id, stu: ps.id, u_admin: admin.id, u_lim: lim.id, u_stu: stu.id }.to_json)
