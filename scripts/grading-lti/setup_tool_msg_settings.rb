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
course = root.courses.create!(name: "MS Course", workflow_state: "available")
admin = User.create!(name: "MS Admin")
admin_p = admin.pseudonyms.create!(unique_id: "ms_admin@example.com", account: root).id
root.account_users.create!(user: admin)
student = User.create!(name: "MS Student")
student_p = student.pseudonyms.create!(unique_id: "ms_student@example.com", account: root).id
course.enroll_student(student, enrollment_state: "active")
tools = %w[r u].to_h do |t|
  [t, root.context_external_tools.create!(name: "MS Tool #{t}", consumer_key: "k", shared_secret: "s", url: "https://ms.example.com/l").id]
end
puts({ root_id: root.id, course_id: course.id, account_id: root.id, admin_p:, student_p:, tools: }.to_json)
