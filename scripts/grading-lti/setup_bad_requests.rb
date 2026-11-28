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
course = root.courses.create!(name: "BR Course", workflow_state: "available")
teacher = User.create!(name: "BR Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "br_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
student = User.create!(name: "BR Student")
course.enroll_student(student, enrollment_state: "active")
col = course.custom_gradebook_columns.create!(title: "Notes")
puts({ root_id: root.id, course_id: course.id, teacher_p:, student_id: student.id, col_id: col.id }.to_json)
