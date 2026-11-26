# Runs under `rails runner` (test env) for http_diff_points_scheme.py.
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
def mk_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
admin, admin_p = mk_user("admin")
root.account_users.create!(user: admin)
teacher, teacher_p = mk_user("teacher")
student, student_p = mk_user("student")

course = Course.create!(name: "Points Scheme Course", course_code: "PSC1", account: root, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

puts({
  root_id: root.id,
  course_id: course.id,
  admin_p:,
  teacher_p:,
  student_p:
}.to_json)
