# Runs under `rails runner` (test env) for http_diff_user_outcome_results.py.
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
sub_acc = root.sub_accounts.create!(name: "Dept Subaccount")
def mk_user(name, short_name = nil)
  u = User.create!(name:, short_name: short_name || name)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: Account.default)
  [u, p.id]
end
admin, admin_p = mk_user("Root Admin")
root.account_users.create!(user: admin)
sub_admin, sub_admin_p = mk_user("Sub Admin")
sub_acc.account_users.create!(user: sub_admin)
teacher, teacher_p = mk_user("Course Teacher")
student, student_p = mk_user("Alice Student", "Alice")
outsider, outsider_p = mk_user("Outsider User")

course = Course.create!(name: "Outcomes Course", course_code: "OC1", account: sub_acc, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

o1 = course.learning_outcomes.create!(short_description: "Outcome One")
course.root_outcome_group.add_outcome(o1)

puts({
  root_id: root.id,
  course_id: course.id,
  student_id: student.id,
  admin_p:,
  sub_admin_p:,
  teacher_p:,
  student_p:,
  outsider_p:
}.to_json)
