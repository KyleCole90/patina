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
course = root.courses.create!(name: "SZ Course", workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
tr, r_p = mk.("SZ Teacher R")
tu, u_p = mk.("SZ Teacher U")
course.enroll_teacher(tr, enrollment_state: "active")
course.enroll_teacher(tu, enrollment_state: "active")
st, s_p = mk.("SZ Student")
course.enroll_student(st, enrollment_state: "active")
a = course.assignments.create!(title: "SZ A", points_possible: 5, submission_types: "online_upload")
puts({ root_id: root.id, course_id: course.id, r_p:, u_p:, s_p:, r_id: tr.id, u_id: tu.id, asg: a.id }.to_json)
