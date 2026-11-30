# frozen_string_literal: true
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
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
def mk(name, account)
  u = User.create!(name: name, workflow_state: "registered", preferences: { fixture: true })
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: account)
  [u, u.access_tokens.create!(purpose: "g", developer_key: DeveloperKey.default).full_token]
end
communities = GroupCategory.communities_for(root)
sides = %w[a b].to_h do |side|
  community = Group.create!(name: "Algebra #{side}", group_category: communities, context: root)
  mod, mtok = mk("moderator#{side}", root)
  member, btok = mk("member#{side}", root)
  community.add_user(member, "accepted", false)
  community.add_user(mod, "accepted", true)
  acct = Account.create!(name: "Other #{side}")
  cat = acct.group_categories.create!(name: "foo")
  agroup = Group.create!(name: "Blah #{side}", group_category: cat, context: acct)
  amod, atok = mk("amod#{side}", root)
  agroup.add_user(amod, "accepted", true)
  target, = mk("target#{side}", acct)
  [side, { s: side, community: community.id, agroup: agroup.id, mtok: mtok, btok: btok, atok: atok, target: "target#{side}@example.com", acct: acct.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
