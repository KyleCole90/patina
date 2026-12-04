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

teacher, teacher_p = make_user(root, "Teacher One")
stu, stu_p = make_user(root, "Student One")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c_fr = root.courses.create!(name: "C Fr", workflow_state: "available", locale: "fr")
[c1, c_fr].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(stu, enrollment_state: "active")
end
puts({ root: root.id, teacher_p: teacher_p.id, stu_p: stu_p.id, c1: c1.id, c_fr: c_fr.id }.to_json)
