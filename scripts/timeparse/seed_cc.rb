# frozen_string_literal: true

# Gate 1 seed for the bulk communication channel reports in non-UTC zones:
# root (no default zone) with a UTC admin and an Auckland admin, and root2
# (America/New_York default) with an admin who has no zone of their own.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
root2 = Account.create!(name: "Root Two", default_time_zone: "America/New_York")

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin Utc")
Account.site_admin.account_users.create!(user: admin)
tzadmin, tzadmin_p = make_user(root, "Admin Auckland", "Pacific/Auckland")
Account.site_admin.account_users.create!(user: tzadmin)
nyadmin, nyadmin_p = make_user(root2, "Admin Ny")
Account.site_admin.account_users.create!(user: nyadmin)
_, outsider_p = make_user(root, "Out Sider")

[[root, "r1"], [root2, "r2"]].each do |acct, tag|
  ["2026-03-08 06:30:00", "2026-03-08 07:30:00", "2026-11-01 05:30:00", "2026-11-01 06:30:00", "2026-07-01 12:00:00"].each_with_index do |ts, i|
    u, = make_user(acct, "Bouncer #{tag} #{i}")
    cc = u.communication_channels.create!(path: "bounce#{tag}#{i}@example.com", path_type: "email", workflow_state: "active")
    cc.update_columns(bounce_count: i + 1, last_bounce_at: Time.utc(*ts.scan(/\d+/).map(&:to_i)))
    un = u.communication_channels.create!(path: "unconf#{tag}#{i}@example.com", path_type: "email")
    un.update_columns(workflow_state: "unconfirmed", created_at: Time.utc(*ts.scan(/\d+/).map(&:to_i)))
  end
end

puts({ root: root.id, root2: root2.id, admin_p: admin_p.id, tzadmin_p: tzadmin_p.id, nyadmin_p: nyadmin_p.id,
       outsider_p: outsider_p.id }.to_json)
