# frozen_string_literal: true
# Setup for wave 14 registration: creation_pending users with a channel, as communication_channels_spec builds them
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
sa = User.create!(name: "Site Admin") { |u| u.workflow_state = "registered" }
pa = sa.pseudonyms.create!(unique_id: "sa@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
Account.site_admin.account_users.create!(user: sa)
adm = User.create!(name: "Admin") { |u| u.workflow_state = "registered" }
pb = adm.pseudonyms.create!(unique_id: "admin@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
Account.default.account_users.create!(user: adm)
unless ENV["NO_PS"]
  PluginSetting.create!(name: "canvadocs", settings: { "api_key" => "blahblahblahblahblah", "base_url" => "http://example.com",
                                                       "annotations_supported" => "1", "account" => "Account.default" })
end
puts({ sa: pa.id, admin: pb.id }.to_json)
