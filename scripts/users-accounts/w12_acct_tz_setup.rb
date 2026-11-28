# frozen_string_literal: true
# Setup for Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
# AlertsController (account + course), and web AccountNotificationsController.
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
root.settings[:enable_alerts] = true
root.default_time_zone = "Lima"
root.save!

# Custom Terms of Service
tos_content = TermsOfServiceContent.create!(account: root, content: "<p>Custom Terms</p>")
tos = TermsOfService.ensure_terms_for_account(root)
tos.update!(terms_type: "custom", passive: true, terms_of_service_content: tos_content)

# Users
admin = User.create!(name: "Admin User", short_name: "Admin", sortable_name: "User, Admin", workflow_state: "registered")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
admin.communication_channels.create!(path: "admin@example.com", path_type: "email", workflow_state: "active")
root.account_users.create!(user: admin)

sa = User.create!(name: "Site Admin", short_name: "SiteAdmin", sortable_name: "Admin, Site", workflow_state: "registered")
sa_p = sa.pseudonyms.create!(account: root, unique_id: "siteadmin@example.com")
sa.communication_channels.create!(path: "siteadmin@example.com", path_type: "email", workflow_state: "active")
Account.site_admin.account_users.create!(user: sa)

student = User.create!(name: "Student User", short_name: "Student", sortable_name: "User, Student", workflow_state: "registered")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
student.communication_channels.create!(path: "student@example.com", path_type: "email", workflow_state: "active")

course = Course.create!(name: "Alerts Course", account: root, workflow_state: "available")
course.enroll_student(student, enrollment_state: "active")

# Custom account role
custom_role = root.roles.create!(name: "Custom Role", base_role_type: "AccountMembership", workflow_state: "active")
student_role = Role.get_built_in_role("StudentEnrollment", root_account_id: root.id)
admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)

# Existing announcements (one started in the past, one in the future with send_message)
n1 = AccountNotification.create!(
  account: root,
  user: admin,
  subject: "Past Start Announcement",
  message: "<p>Hello from announcement one</p>",
  icon: "calendar",
  start_at: 2.days.ago.change(usec: 0),
  end_at: 5.days.from_now.change(usec: 0)
)
n1.account_notification_roles.create!(role_id: admin_role.id)
n1.account_notification_roles.create!(role_id: student_role.id)

n2 = AccountNotification.create!(
  account: root,
  user: admin,
  subject: "Future Announcement",
  message: "Plain text future notice",
  icon: "error",
  start_at: 2.days.from_now.change(usec: 0),
  end_at: 10.days.from_now.change(usec: 0),
  send_message: true
)
n2.account_notification_roles.create!(role_id: nil)

# Existing alerts
a1 = root.alerts.create!(
  recipients: [:student, :teachers],
  criteria: [
    { criterion_type: "Interaction", threshold: 1 },
    { criterion_type: "UngradedCount", threshold: 2 },
    { criterion_type: "UngradedTimespan", threshold: 3 }
  ],
  repetition: 1
)
a2 = root.alerts.create!(
  recipients: [{ role_id: custom_role.id }, :student],
  criteria: [{ criterion_type: "Interaction", threshold: 7 }]
)

puts({
  account_id: root.id,
  course_id: course.id,
  custom_role_id: custom_role.id,
  student_role_id: student_role.id,
  announcements: [n1.id, n2.id],
  alerts: [a1.id, a2.id],
  users: {
    admin: { id: admin.id, pseudonym: admin_p.id },
    site_admin: { id: sa.id, pseudonym: sa_p.id },
    student: { id: student.id, pseudonym: student_p.id }
  }
}.to_json)
