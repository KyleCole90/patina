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
course = root.courses.create!(name: "GP Course", workflow_state: "available")
other = root.courses.create!(name: "GP Other", workflow_state: "available")
def mk(name, root)
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
teacher, teacher_p = mk("GP Teacher", root)
course.enroll_teacher(teacher, enrollment_state: "active")
_outsider, outsider_p = mk("GP Outsider", root)
grp = course.grading_period_groups.create!(title: "G")
own = grp.grading_periods.create!(title: "Own", start_date: 1.month.ago, end_date: 1.month.from_now)
ogrp = other.grading_period_groups.create!(title: "O")
foreign = ogrp.grading_periods.create!(title: "Foreign", start_date: 1.month.ago, end_date: 1.month.from_now)
puts({ root_id: root.id, course_id: course.id, own_id: own.id, foreign_id: foreign.id, teacher_p:, outsider_p: }.to_json)
