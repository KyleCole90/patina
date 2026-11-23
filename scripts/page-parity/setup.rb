# Runs under `rails runner` (test env) for page-parity. Empties the DB the
# way the spec harness does between examples, then builds a root account,
# a course, and one user per role, and prints their pseudonym ids as JSON.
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
course = Course.create!(account: root, name: "Parity 101", course_code: "P101", workflow_state: "available")

def user(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  u
end
student = user("student")
course.enroll_student(student, enrollment_state: "active")
teacher = user("teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
admin = user("admin")
root.account_users.create!(user: admin)
nobody = user("nobody")
contrast = user("contrast")
contrast.enable_feature!(:high_contrast)
course.enroll_student(contrast, enrollment_state: "active")
teacher.communication_channels.create!(path: "teacher@example.com", path_type: "email").confirm!
Notification.create!(name: "Grading Stuff", category: "Grading")
# Rails saves these on a user's first page view; do it here so both
# servers see the same rows
User.where.not(id: nil).find_each { |u| u.update!(features_used: "cc_prefs") }

puts JSON.generate(
  course: course.id,
  account: root.id,
  student: student.pseudonym.id,
  teacher: teacher.pseudonym.id,
  admin: admin.pseudonym.id,
  nobody: nobody.pseudonym.id,
  contrast: contrast.pseudonym.id
)
