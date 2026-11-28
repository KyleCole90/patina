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
root.canvas_authentication_provider.update!(self_registration: ENV.fetch("W12_SELF_REG", "all"))
root.enable_feature!(:login_registration_ui_identity) if ENV["W12_IDENTITY"] == "1"
admin = User.create!(name: "Ad Min", workflow_state: "registered")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
puts({ pseudonyms: { admin: admin_p.id } }.to_json)
