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
c2 = Course.create!(name: "Unpublished Course", account: root)
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
teacher, teacher_p = mk.call("Tea Cher")
course.enroll_teacher(teacher, enrollment_state: "active")
student, student_p = mk.call("Stu Dent")
course.enroll_student(student, enrollment_state: "active")
c2.enroll_student(student, enrollment_state: "active")
student.communication_channels.create!(path: "stu@example.com", path_type: "email").confirm!
sis, _ = mk.call("Sis Person")
sis.pseudonyms.first.update!(sis_user_id: "SIS-1", integration_id: "INT-1")
nobody, _ = mk.call("No Body")
admin, admin_p = mk.call("Ad Min")
root.account_users.create!(user: admin)
nolog = User.create!(name: "No Login", workflow_state: "registered")
course.enroll_student(nolog, enrollment_state: "active")
loose = User.create!(name: "Loose User", workflow_state: "registered")
other, other_p = mk.call("Oth Er")
course.enroll_student(other, enrollment_state: "active")
EnrollmentState.find_each(&:ensure_current_state)

root.enable_feature!(:temporary_enrollments)
sub = root.sub_accounts.create!(name: "Sub Account")
subadmin, _ = mk.call("Sub Admin")
sub.account_users.create!(user: subadmin)
role = custom_account_role("Limited Admin", account: root) rescue Role.create!(name: "Limited Admin", base_role_type: "AccountMembership", account: root)
roleadmin, roleadmin_p = mk.call("Role Admin")
root.account_users.create!(user: roleadmin, role:)
deladmin, _ = mk.call("Former Admin")
root.account_users.create!(user: deladmin).destroy
siteadmin, siteadmin_p = mk.call("Site Admin Person")
Account.site_admin.account_users.create!(user: siteadmin)
Account.create!(name: "Another Root")
Account.create!(name: "aardvark root")
puts({ account: root.id, pseudonyms: { teacher: teacher_p.id, admin: admin_p.id, other: other_p.id, roleadmin: roleadmin_p.id, siteadmin: siteadmin_p.id },
       teacher: teacher.id, student: student.id, sis: sis.id, nobody: nobody.id, nolog: nolog.id, loose: loose.id,
       admin: admin.id, subadmin: subadmin.id, roleadmin: roleadmin.id, deladmin: deladmin.id }.to_json)
