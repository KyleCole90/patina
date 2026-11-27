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
root.allowed_services = "+avatars"
root.save!
course = Course.create!(name: "Avatar Course", account: root, workflow_state: "available")
mk = lambda do |name, state = nil|
  u = User.create!(name:, workflow_state: "registered")
  u.update_columns(avatar_state: state, avatar_image_url: "http://example.com/a.png", avatar_image_source: "external") if state
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
admin, admin_p = mk.call("Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = mk.call("Teacher One")
course.enroll_teacher(teacher, enrollment_state: "active")
student, student_p = mk.call("Student One")
course.enroll_student(student, enrollment_state: "active")
targets = (1..6).map do |i|
  u, _ = mk.call("Target #{i}", %w[submitted approved submitted submitted submitted reported][i - 1])
  course.enroll_student(u, enrollment_state: "active")
  u
end
bulk, _ = mk.call("Bulk Doe Jr", "submitted")
course.enroll_student(bulk, enrollment_state: "active")
bulk.update_columns(short_name: nil, sortable_name: nil, reminder_time_for_due_dates: nil,
                    reminder_time_for_grading: nil, lti_id: nil, uuid: nil)
targets << bulk
puts({ pseudonyms: { admin: admin_p.id, teacher: teacher_p.id, student: student_p.id },
       targets: targets.map(&:id), course: course.id }.to_json)
