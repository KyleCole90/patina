# frozen_string_literal: true
# Gate 1 fixture for confirmations re_send: twin sides a (Rails) and b (Rust).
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
Notification.create!(name: "Confirm Email Communication Channel", category: "Registration")
Notification.create!(name: "Confirm SMS Communication Channel", category: "Registration")
sides = {}
%w[a b].each do |s|
  mk = lambda do |name, state = "registered"|
    u = User.create!(name: "#{name} #{s}", workflow_state: state)
    p = u.pseudonyms.create!(unique_id: "#{name.downcase}#{s}@example.com", account: root)
    [u, p]
  end
  u, p = mk.call("Owner")
  email = u.communication_channels.create!(path: "owner#{s}@example.com")
  sms = u.communication_channels.create!(path: "801123555#{(s == "a") ? 5 : 6}@example.com", path_type: "sms")
  limit = u.communication_channels.create!(path: "limit#{s}@example.com")
  limit.update_columns(confirmation_sent_count: 3)
  bounce = u.communication_channels.create!(path: "bounce#{s}@example.com")
  bounce.update_columns(bounce_count: 3)
  active = u.communication_channels.create!(path: "active#{s}@example.com")
  active.confirm!
  other, op = mk.call("Other")
  other_cc = other.communication_channels.create!(path: "other#{s}@example.com")
  sides[s] = { root: root.id, owner: u.id, owner_p: p.id, email: email.id, sms: sms.id, limit: limit.id, bounce: bounce.id,
               active: active.id, other: other.id, other_p: op.id, other_cc: other_cc.id }
end
puts({ sides: }.to_json)
