# frozen_string_literal: true
# Shared wave 14 setup prelude: empty every table, then the dummy root.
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
def w14_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")]
end
# ids every side creates in the same order (roles, account users,
# enrollments, notifications), so the diff can name them
def w14_more_ids
  out = {}
  { role: Role, au: AccountUser, enr: Enrollment, an: AccountNotification, cc: CommunicationChannel }.each do |p, m|
    m.order(:id).pluck(:id).each_with_index { |id, i| out["#{p}_#{i}"] = id }
  end
  out
end
