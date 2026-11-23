# Runs under `rails runner` (test env) for http_diff.py. Empties the slot's
# DB, then builds accounts, admins with tokens, and developer keys with
# bindings in every state the dev-keys routes read, and prints ids and
# tokens as JSON.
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
DeveloperKey.instance_variable_set(:@special_keys, {})

site_admin = Account.site_admin
root = Account.default
sub = root.sub_accounts.create!(name: "sub", root_account: root)
other = Account.create!(name: "other root")

def user_with_token(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, u.access_tokens.create!(purpose: "test").full_token, p.id]
end
out = {}
%w[siteadmin admin subadmin otheradmin nokeys plain].each do |name|
  u, tok, pid = user_with_token(name)
  out[name] = tok
  out["#{name}_pseudonym"] = pid
  out["#{name}_id"] = u.id
end
users = out.slice(*%w[siteadmin admin subadmin otheradmin nokeys plain].map { |n| "#{n}_id" }).transform_values { |id| User.find(id) }
site_admin.account_users.create!(user: users["siteadmin_id"])
root.account_users.create!(user: users["admin_id"])
sub.account_users.create!(user: users["subadmin_id"])
other.account_users.create!(user: users["otheradmin_id"])
role = custom_role = root.roles.create!(name: "No Keys", base_role_type: "AccountMembership")
root.role_overrides.create!(role: custom_role, permission: "manage_developer_keys", enabled: false)
root.role_overrides.create!(role: custom_role, permission: "manage_account_settings", enabled: true)
root.account_users.create!(user: users["nokeys_id"], role:)

t = Time.zone.parse("2025-03-04T05:06:07.891Z")
sa1 = DeveloperKey.create!(name: "SA hidden", email: "sa@example.com", redirect_uris: ["http://example.com"], icon_url: "/images/delete.png")
sa2 = DeveloperKey.create!(name: "SA allow", notes: "<b>notes</b> & more")
sa2.update!(visible: true)
sa2.developer_key_account_bindings.first.update!(workflow_state: "allow")
root.developer_key_account_bindings.create!(developer_key: sa2, workflow_state: "on")
sa3 = DeveloperKey.create!(name: "SA on", scopes: ["url:GET|/api/v1/accounts/:account_id/scopes"], require_scopes: true)
sa3.update!(visible: true)
sa3.developer_key_account_bindings.first.update!(workflow_state: "on")
sa4 = DeveloperKey.create!(name: "SA deleted")
sa4.update!(visible: true)
sa4.destroy
sa5 = DeveloperKey.create!(name: "SA inactive", vendor_code: "vc")
sa5.update!(visible: true)
sa5.deactivate!

rk1 = root.developer_keys.create!(name: "Cool Tool", email: "admin@example.com", redirect_uris: ["http://example.com", "https://b.example/x"],
                                 redirect_uri: "http://a/", icon_url: "/images/delete.png", notes: "n", unified_tool_id: "utid",
                                 scopes: ["url:GET|/api/v1/courses/:course_id/assignment_groups", "url:POST|/api/v1/courses/:course_id/assignment_groups"],
                                 require_scopes: true, allow_includes: true, client_credentials_audience: "external")
rk1.update_columns(created_at: t)
rk2 = root.developer_keys.create!(name: "With tokens")
tok = users["plain_id"].access_tokens.create!(purpose: "k", developer_key: rk2)
tok.update_columns(last_used_at: t)
users["plain_id"].access_tokens.create!(purpose: "k2", developer_key: rk2)
rk2.update_columns(access_token_count: 2)
rk3 = root.developer_keys.create!(name: "Inactive root")
rk3.deactivate!
rk4 = root.developer_keys.create!(name: "Deleted root")
rk4.destroy
rk5 = root.developer_keys.create!(name: "Root on")
rk5.developer_key_account_bindings.first.update!(workflow_state: "on")
11.times { |i| root.developer_keys.create!(name: "tool #{i}") }
ok1 = other.developer_keys.create!(name: "Other root key")

out.merge!(site_admin: site_admin.id, root: root.id, sub: sub.id, other: other.id,
           sa1: sa1.id, sa2: sa2.id, sa3: sa3.id, sa4: sa4.id, sa5: sa5.id,
           rk1: rk1.id, rk2: rk2.id, rk3: rk3.id, rk4: rk4.id, rk5: rk5.id, ok1: ok1.id,
           default_key: DeveloperKey.default.id)
puts JSON.generate(out)
