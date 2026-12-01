# frozen_string_literal: true
# Gate 1 fixtures for csp_settings with external tools (read-only GETs, one shared fixture).
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
root = Account.default
admin = User.create!(name: "admin", workflow_state: "registered")
admin.pseudonyms.create!(unique_id: "csp_admin@example.com", account: root)
root.account_users.create!(user: admin)
tok = admin.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token
sub = root.sub_accounts.create!(name: "sub")
sub2 = sub.sub_accounts.create!(name: "sub2")
course = Course.create!(name: "C", account: sub2, workflow_state: "available")
off = Course.create!(name: "Off", account: sub, workflow_state: "available")
root.enable_csp!
root.add_domain!("example1.com")
mk = ->(ctx, attrs) { ctx.context_external_tools.create!({ name: "t", consumer_key: "k", shared_secret: "s" }.merge(attrs)) }
mk.call(sub, name: "domain tool", domain: "Example2.com")
mk.call(sub, name: "same domain", domain: "example2.com")
mk.call(root, name: "url tool", url: "https://Launch.Example3.com/launch")
mk.call(sub2, name: "url in domain", domain: "http://x4.example.com/path")
mk.call(sub, name: "deleted", domain: "gone.example.com").destroy
mk.call(course, name: "course tool", domain: "course.example.com")
mk.call(off, name: "other course", domain: "other.example.com")
puts({ tok:, root: root.id, sub: sub.id, sub2: sub2.id, course: course.id, off: off.id }.to_json)
