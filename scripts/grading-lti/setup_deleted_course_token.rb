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
admin = User.create!(name: "DC Admin")
admin.pseudonyms.create!(unique_id: "dc_admin@example.com", account: root)
root.account_users.create!(user: admin)
teacher = User.create!(name: "DC Teacher")
teacher.pseudonyms.create!(unique_id: "dc_teacher@example.com", account: root)
course = root.courses.create!(name: "DC Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
section = course.course_sections.create!(name: "DC Sec")
course.destroy
tokens = { admin: admin.access_tokens.create!(purpose: "t").full_token, teacher: teacher.access_tokens.create!(purpose: "t").full_token }
puts({ root_id: root.id, course_id: course.id, section_id: section.id, account_id: root.id, tokens: }.to_json)
