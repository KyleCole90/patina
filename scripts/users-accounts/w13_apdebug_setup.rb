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
admin = User.create!(name: "Admin", workflow_state: "registered")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", account: root)
root.account_users.create!(user: admin)
stu = User.create!(name: "Stu", workflow_state: "registered")
ps = stu.pseudonyms.create!(unique_id: "stu@example.com", account: root)
saml = root.authentication_providers.create!(auth_type: "saml", idp_entity_id: "http://example.com/saml1", log_in_url: "http://example.com/saml1/sli", log_out_url: "http://example.com/saml1/slo", certificate_fingerprint: "AF:E7:1C:28:EF:74:0B:C8:74:25:BE:13:A2:26:3D:37:97:1D:A1:F9")
cas = root.authentication_providers.create!(auth_type: "cas", auth_base: "http://example.com/cas")
puts({ account_id: root.id, admin: pa.id, stu: ps.id, saml: saml.id, cas: cas.id }.to_json)
