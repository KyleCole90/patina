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
root.default_enrollment_term
root.manually_created_courses_account

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.gsub(/\s+/, '_')}@example.com", path_type: "email", workflow_state: "active")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
student = mk_user(root, "Student User")

# Limited admin with only manage_courses_add
lrole = root.roles.create!(name: "CourseCreator", base_role_type: "AccountMembership")
root.role_overrides.create!(permission: "manage_courses_add", enabled: true, role: lrole)
limited = mk_user(root, "Limited Admin")
root.account_users.create!(user: User.find(limited[:id]), role: lrole)

term = root.enrollment_terms.create!(name: "Fall 2026")
sub = root.sub_accounts.create!(name: "Sub Account")

# Existing active course with SIS ID for duplicate SIS test + syllabus_body test
existing = root.courses.create!(name: "Existing Course", sis_source_id: "SIS-TAKEN", workflow_state: "available", syllabus_body: "<p>Hello syllabus</p>")
existing.enroll_student(User.find(student[:id]), enrollment_state: "active")

# Deleted courses for SIS reactivation (one for Rails, one for Rust)
del_rails = root.courses.create!(name: "Old Reactivated", sis_source_id: "SIS-REACT-RAILS")
del_rails.destroy
del_rust = root.courses.create!(name: "Old Reactivated", sis_source_id: "SIS-REACT-RUST")
del_rust.destroy

# K5 sub-account with homeroom course
k5_acct = root.sub_accounts.create!(name: "K5 Sub")
k5_acct.settings[:enable_as_k5_account] = { value: true, locked: false }
k5_acct.save!
homeroom = k5_acct.courses.create!(name: "Homeroom 1", homeroom_course: true, workflow_state: "available")

# Template sub-account
tpl_acct = root.sub_accounts.create!(name: "Template Sub")
tpl_course = tpl_acct.courses.create!(name: "Template Course", template: true)
tpl_course.assignments.create!(title: "Template Assignment")
tpl_acct.update!(course_template: tpl_course)

puts({
  users: { admin:, student:, limited: },
  root_id: root.id,
  sub_id: sub.id,
  term_id: term.id,
  existing_id: existing.id,
  k5_acct_id: k5_acct.id,
  homeroom_id: homeroom.id,
  tpl_acct_id: tpl_acct.id,
}.to_json)
