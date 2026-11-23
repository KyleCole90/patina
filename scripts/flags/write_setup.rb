# Runs under `rails runner` (test env) for write_diff.sh. Empties the slot's
# DB, builds accounts, users and courses plus a few known flags for the
# feature-flag writes to act on, and prints the ids as JSON.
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
site_admin = Account.site_admin
root = Account.default
sub = root.sub_accounts.create!(name: "sub", root_account: root)
course = Course.create!(account: sub, root_account: root, name: "c", workflow_state: "available")
def user_with_pseudonym(name)
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)]
end
admin, admin_p = user_with_pseudonym("admin")
root.account_users.create!(user: admin)
sa, sa_p = user_with_pseudonym("siteadmin")
site_admin.account_users.create!(user: sa)
teacher, teacher_p = user_with_pseudonym("teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
student, student_p = user_with_pseudonym("student")
course.enroll_student(student, enrollment_state: "active")
# flags the writes find: one to delete on each kind of context, and a lock
root.feature_flags.create!(feature: "outcome_gradebook", state: "allowed_on")
sub.feature_flags.create!(feature: "submission_comment_media_auto_captioning", state: "on")
root.feature_flags.create!(feature: "student_outcome_gradebook", state: "on")
course.feature_flags.create!(feature: "anonymous_instructor_annotations", state: "on")
teacher.feature_flags.create!(feature: "high_contrast", state: "on")
puts JSON.generate({
                     site_admin: site_admin.id, root: root.id, sub: sub.id, course: course.id,
                     pseudonyms: { admin: admin_p.id, siteadmin: sa_p.id, teacher: teacher_p.id, student: student_p.id },
                     teacher_id: teacher.id, student_id: student.id
                   })
