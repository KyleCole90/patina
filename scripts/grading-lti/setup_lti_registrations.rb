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
admin = User.create!(name: "LR Admin")
admin_p = admin.pseudonyms.create!(unique_id: "lr_admin@example.com", account: root).id
root.account_users.create!(user: admin)
teacher = User.create!(name: "LR Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "lr_teacher@example.com", account: root).id
puts({ root_id: root.id, admin_p:, teacher_p: }.to_json)
