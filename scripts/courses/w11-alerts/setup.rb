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

Account.site_admin
root = Account.default
root.manually_created_courses_account
root.settings[:enable_alerts] = true
root.save!

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
student = mk_user(root, "Student User")
outsider = mk_user(root, "Outsider User")

c1 = Course.create!(name: "Alerts Course", course_code: "ALR101", account: root, root_account: root, workflow_state: "available")
c1.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c1.enroll_student(User.find(student[:id]), enrollment_state: "active")
c1.alerts.create!(
  recipients: [:student, :teachers],
  criteria: [
    { criterion_type: "Interaction", threshold: 1 },
    { criterion_type: "UngradedCount", threshold: 2 },
    { criterion_type: "UngradedTimespan", threshold: 3 }
  ],
  repetition: 1
)

c2 = Course.create!(name: "No Alerts Course", course_code: "ALR102", account: root, root_account: root, workflow_state: "available")
c2.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")

puts({ users: { admin:, teacher:, student:, outsider: }, c1: c1.id, c2: c2.id }.to_json)
