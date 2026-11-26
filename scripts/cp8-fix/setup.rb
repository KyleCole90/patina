# frozen_string_literal: true
# Seeds the slot DB for the cp8 authenticity_token parity run.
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

def mk_user(root, name, admin: false)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
student = mk_user(root, "Student User")
outsider = mk_user(root, "Outsider User")

c = Course.create!(name: "Token Course", account: root, root_account: root, workflow_state: "available", default_view: "modules")
c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c.enroll_student(User.find(student[:id]), enrollment_state: "active")
sec = c.course_sections.create!(name: "Section B")
m = c.context_modules.create!(name: "Week 1")
a = c.assignments.create!(title: "Essay", workflow_state: "published")
m.add_item(type: "assignment", id: a.id)
root.enrollment_terms.create!(name: "Fall Term")
c2 = Course.create!(name: "Empty Modules", account: root, root_account: root, workflow_state: "available", default_view: "modules")
c2.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c2.enroll_student(User.find(student[:id]), enrollment_state: "active")

puts({ users: { admin:, teacher:, student:, outsider: }, course: c.id, empty_course: c2.id, section: sec.id, account: root.id }.to_json)
