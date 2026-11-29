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
root.settings[:enable_profiles] = true
root.save!
course = Course.create!(name: "Prof Course", account: root, workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.tr(' ', '_')}@example.com", path_type: "email", workflow_state: "active")
  [u, p]
end
student, student_p = mk.call("Stu Dent")
teacher, teacher_p = mk.call("Tea Cher")
admin, admin_p = mk.call("Ad Min")
root.account_users.create!(user: admin)
course.enroll_student(student, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")
student.profile.update!(title: "Learner", bio: "Hello <b>bio</b>")
student.profile.links.create!(url: "http://example.com", title: "Site")
root.enable_service(:avatars)
root.save!
teacher.update!(avatar_state: "locked")
[student, teacher, admin].each(&:profile_pics_folder)
puts({ pseudonyms: { student: student_p.id, teacher: teacher_p.id, admin: admin_p.id },
       users: { student: student.id, teacher: teacher.id, admin: admin.id } }.to_json)
