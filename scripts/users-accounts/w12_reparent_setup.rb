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
a1 = root.sub_accounts.create!(name: "A1")
a2 = root.sub_accounts.create!(name: "A2"); a2.update!(sis_source_id: "sis1")
sub = a1.sub_accounts.create!(name: "Sub")
gone = root.sub_accounts.create!(name: "Gone"); gone.destroy
other_root = Account.create!(name: "Other Root")
a3 = other_root.sub_accounts.create!(name: "A3")
admin = User.create!(name: "Root Admin")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
subadmin = User.create!(name: "Sub Admin")
subadmin_p = subadmin.pseudonyms.create!(account: root, unique_id: "subadmin@example.com")
sub.account_users.create!(user: subadmin)
a1admin = User.create!(name: "A1 Admin")
a1admin_p = a1admin.pseudonyms.create!(account: root, unique_id: "a1admin@example.com")
a1.account_users.create!(user: a1admin)
puts({ pseudonyms: { admin: admin_p.id, subadmin: subadmin_p.id, a1admin: a1admin_p.id },
       root: root.id, a1: a1.id, a2: a2.id, sub: sub.id, gone: gone.id, a3: a3.id }.to_json)
