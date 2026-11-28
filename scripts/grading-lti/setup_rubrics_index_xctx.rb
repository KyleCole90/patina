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
course = root.courses.create!(name: "RX Course", workflow_state: "available")
teacher = User.create!(name: "RX Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "rx_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
admin = User.create!(name: "RX Admin")
admin_p = admin.pseudonyms.create!(unique_id: "rx_admin@example.com", account: root).id
root.account_users.create!(user: admin)
crit = { criteria: { "0" => { description: "C", points: 3, ratings: { "0" => { description: "F", points: 3 }, "1" => { description: "N", points: 0 } } } } }
acct_rubric = root.rubrics.create!(title: "Account Rubric", user: admin)
acct_rubric.update_criteria(crit.merge(title: "Account Rubric"))
acct_rubric.associate_with(course, course, purpose: "bookmark")
own = course.rubrics.create!(title: "Course Rubric", user: teacher)
own.update_criteria(crit.merge(title: "Course Rubric"))
own.associate_with(course, course, purpose: "bookmark")
puts({ root_id: root.id, course_id: course.id, teacher_p:, admin_p: }.to_json)
