# frozen_string_literal: true
# Setup for Wave 11 Target 4 Gate 1: update_avatar_image, profile#update,
# users#update complex fields (event, email, avatar), and user_lists RFC + v1.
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
root.settings[:can_add_pronouns] = true
root.settings[:can_change_pronouns] = true
root.settings[:pronouns] = %w[she_her he_him they_them]
root.save!

course = Course.create!(name: "User List Course", account: root, workflow_state: "available")

admin = User.create!(name: "Admin User", short_name: "Admin", sortable_name: "User, Admin", workflow_state: "registered")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
admin.communication_channels.create!(path: "admin@example.com", path_type: "email", workflow_state: "active")
root.account_users.create!(user: admin)
student = User.create!(name: "Student User", workflow_state: "registered")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
student.communication_channels.create!(path: "student@example.com", path_type: "email", workflow_state: "active")
course.enroll_student(student, enrollment_state: "active")
other = User.create!(name: "Other User", workflow_state: "registered")
other_p = other.pseudonyms.create!(account: root, unique_id: "other@example.com")
other.communication_channels.create!(path: "other@example.com", path_type: "email", workflow_state: "active")
puts({ account_id: root.id, course_id: course.id,
       users: { admin: { pseudonym: admin_p.id }, student: { pseudonym: student_p.id } } }.to_json)
