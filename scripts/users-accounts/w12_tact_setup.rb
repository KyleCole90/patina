# frozen_string_literal: true
# Setup for wave 10 Gate 1: GET /profile/settings parity diff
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
course = Course.create!(name: "Interaction Course", account: root, workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
teacher, teacher_p = mk.call("Tea Cher")
course.enroll_teacher(teacher, enrollment_state: "active")
s1, _ = mk.call("Alpha Student")
s2, _ = mk.call("Beta Student")
e1 = course.enroll_student(s1, enrollment_state: "active")
e2 = course.enroll_student(s2, enrollment_state: "active")
admin, admin_p = mk.call("Ad Min")
root.account_users.create!(user: admin)
a1 = course.assignments.create!(title: "Essay One", points_possible: 10, submission_types: "online_text_entry")
a1.submit_homework(s1, submission_type: "online_text_entry", body: "hi")
a2 = course.assignments.create!(title: "Essay Two", points_possible: 10, submission_types: "online_text_entry")
sub = a2.submit_homework(s2, submission_type: "online_text_entry", body: "yo")
a2.grade_student(s2, grade: 8, grader: teacher)
sub.reload.add_comment(author: teacher, comment: "nice")
puts({ pseudonyms: { teacher: teacher_p.id, admin: admin_p.id }, course: course.id, teacher: teacher.id, admin: admin.id }.to_json)
