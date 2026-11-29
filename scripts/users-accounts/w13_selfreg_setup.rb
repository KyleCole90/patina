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
admin = User.create!(name: "Admin")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
root.account_users.create!(user: admin)
ap = root.canvas_authentication_provider || root.authentication_providers.create!(auth_type: "canvas")
ap.update_attribute(:self_registration, ENV["SELFREG_OFF"] ? false : true)
puts({ account_id: root.id, admin: pa.id }.to_json)
