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

Account.site_admin
root = Account.default
root.allowed_services = "+avatars"
root.settings[:can_add_pronouns] = true
root.settings[:pronouns] = %w[she_her he_him they_them]
root.settings[:mfa_settings] = :required_for_admins
root.save!

course = Course.create!(name: "Profile Course", account: root, workflow_state: "available")

# 1. Admin with SIS pseudonym (has read_sis)
admin = User.create!(name: "Admin User", short_name: "Admin", sortable_name: "User, Admin", workflow_state: "registered")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com", sis_user_id: "SIS-ADMIN-1")
admin.communication_channels.create!(path: "admin@example.com", path_type: "email", workflow_state: "active")
admin.communication_channels.create!(path: "admin2@example.com", path_type: "email", workflow_state: "active")
root.account_users.create!(user: admin)

# 2. Student with SIS pseudonym (NO read_sis — must NEVER receive sis_user_id!)
student = User.create!(name: "Student User", short_name: "Student", sortable_name: "User, Student", workflow_state: "registered")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com", sis_user_id: "SIS-SECRET-99")
student.communication_channels.create!(path: "student@example.com", path_type: "email", workflow_state: "active")
course.enroll_student(student, enrollment_state: "active")

# 3. Teacher (non-student enrollment, with OTP configured and Time preference)
teacher = User.create!(name: "Teacher User", short_name: "Teacher", sortable_name: "User, Teacher", workflow_state: "registered")
teacher.preferences[:read_notification_privacy_info] = Time.now.utc
teacher.otp_secret_key = "JBSWY3DPEHPK3PXP"
teacher.save!
teacher_p = teacher.pseudonyms.create!(account: root, unique_id: "teacher@example.com")
teacher.communication_channels.create!(path: "teacher@example.com", path_type: "email", workflow_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")

# 4. Unregistered user
unreg = User.create!(name: "Unreg User", short_name: "Unreg", sortable_name: "User, Unreg", workflow_state: "creation_pending")
unreg_p = unreg.pseudonyms.create!(account: root, unique_id: "unreg@example.com")
unreg.communication_channels.create!(path: "unreg@example.com", path_type: "email", workflow_state: "unconfirmed")

# wave 13: visible access tokens on the settings page
student.access_tokens.create!(purpose: "My script", permanent_expires_at: Time.utc(2030, 5, 1, 14, 30))
dk = DeveloperKey.create!(name: "Cool App", account: nil)
admin.access_tokens.create!(purpose: "api", developer_key: dk).update_column(:last_used_at, Time.utc(2026, 2, 3, 9, 0))
teacher.access_tokens.create!(purpose: "one")
teacher.access_tokens.create!(purpose: "two")
puts({
  users: {
    admin: { id: admin.id, pseudonym: admin_p.id },
    student: { id: student.id, pseudonym: student_p.id },
    teacher: { id: teacher.id, pseudonym: teacher_p.id },
    unreg: { id: unreg.id, pseudonym: unreg_p.id }
  }
}.to_json)
