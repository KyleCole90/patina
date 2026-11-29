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
course = root.courses.create!(name: "GC Course", course_code: "GC 1/2", workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
tr, tr_p = mk.("GC Teacher R")
tu, tu_p = mk.("GC Teacher U")
course.enroll_teacher(tr, enrollment_state: "active")
course.enroll_teacher(tu, enrollment_state: "active")
_s, s_p = mk.("GC Student")
course.enroll_student(_s, enrollment_state: "active")
a = course.assignments.create!(title: "GC A", points_possible: 5)
root.settings[:allow_gradebook_show_first_last_names] = true
root.save!
Account.site_admin.enable_feature!(:gradebook_show_first_last_names)

puts({ root_id: root.id, course_id: course.id, r_p: tr_p, u_p: tu_p, r_id: tr.id, u_id: tu.id, s_p:, asg: a.id }.to_json)
