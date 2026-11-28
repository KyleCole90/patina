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
root.allow_self_enrollment!

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.gsub(/\s+/, '_')}@example.com", path_type: "email", workflow_state: "active")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

teacher = mk_user(root, "Teacher")
student = mk_user(root, "Student")
other = mk_user(root, "Other")
c = root.courses.create!(name: "SelRel", workflow_state: "available", default_view: "modules")
sec = c.course_sections.create!(name: "B")
c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c.enroll_student(User.find(student[:id]), enrollment_state: "active")
c.enroll_student(User.find(other[:id]), enrollment_state: "active", section: sec)
a = c.assignments.create!(title: "Only B", only_visible_to_overrides: true, submission_types: "online_text_entry")
a.assignment_overrides.create!(set: sec)
m = c.context_modules.create!(name: "Mod", workflow_state: "active")
m.add_item(type: "assignment", id: a.id)
m.assignment_overrides.create!(set: sec)
# no modules: the course home's empty-modules path, with only item overrides
c2 = root.courses.create!(name: "SelRel empty", workflow_state: "available", default_view: "modules")
sec2 = c2.course_sections.create!(name: "B")
c2.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c2.enroll_student(User.find(student[:id]), enrollment_state: "active")
c2.enroll_student(User.find(other[:id]), enrollment_state: "active", section: sec2)
a2 = c2.assignments.create!(title: "Only B", only_visible_to_overrides: true, submission_types: "online_text_entry")
a2.assignment_overrides.create!(set: sec2)
puts({ courses: [c.id, c2.id], users: { teacher:, student:, other: } }.to_json)
