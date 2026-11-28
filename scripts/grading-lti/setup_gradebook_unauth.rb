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
Account.site_admin
root = Account.default
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
course = root.courses.create!(name: "GU Course", course_code: "GU1", workflow_state: "available")
s, s_p = mk.("GU Student")
course.enroll_student(s, enrollment_state: "active")
_o, o_p = mk.("GU Outsider")
ta, ta_p = mk.("GU Observer")
course.enroll_user(ta, "ObserverEnrollment", enrollment_state: "active")
puts({ root_id: root.id, course_id: course.id, s_p:, o_p:, ob_p: ta_p }.to_json)
