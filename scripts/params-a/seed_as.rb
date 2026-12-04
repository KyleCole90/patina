# frozen_string_literal: true

# Gate 1 seed for group category validations and categories without a context.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})


def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
stu, stu_p = make_user(root, "Student One")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c2 = root.courses.create!(name: "C2", workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(stu, enrollment_state: "active")
a1 = c1.assignments.create!(title: "A1", points_possible: 10, workflow_state: "published", sis_source_id: "A1-SIS", integration_id: "INT-1")
a2 = c1.assignments.create!(title: "A2", points_possible: 5, workflow_state: "published")
c2.assignments.create!(title: "Other", workflow_state: "published", sis_source_id: "TAKEN")
puts({ root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, stu_p: stu_p.id, c1: c1.id,
       a1: a1.id, a2: a2.id }.to_json)
