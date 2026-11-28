# frozen_string_literal: true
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
DeveloperKey.create!(name: "ML Key", redirect_uris: ["http://localhost/test/mock_lti/ui"])
exp = 10.minutes.from_now
hints = {
  with_port: Canvas::Security.create_jwt({ verifier: "v1", canvas_domain: "172.18.0.9:4567", context_type: "Course", context_id: 1 }, exp),
  no_port: Canvas::Security.create_jwt({ verifier: "v2", canvas_domain: "canvas.example.org", context_type: "Course", context_id: 1 }, exp),
}
puts({ root_id: root.id, hints: }.to_json)
