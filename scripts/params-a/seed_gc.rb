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
_out, out_p = make_user(root, "Outsider One")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c2 = root.courses.create!(name: "C2", workflow_state: "available")
[c1, c2].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(stu, enrollment_state: "active")
end
set_a = c1.group_categories.create!(name: "Set A")
set_b = c1.group_categories.create!(name: "Set B", group_limit: 3)
set_a.groups.create!(name: "A1", context: c1)
nc = c1.group_categories.create!(name: "Tags", non_collaborative: true)
acct_cat = root.group_categories.create!(name: "Acct Set")
# 40 differentiation tags fill c2 (5 per tag set)
tags = nil
8.times do |k|
  set = c2.group_categories.create!(name: k.zero? ? "Full" : "Full #{k}", non_collaborative: true)
  tags ||= set
  5.times { |i| set.groups.create!(name: "T#{k}-#{i}", context: c2, non_collaborative: true) }
end
noctx = c1.group_categories.create!(name: "No Context")
noctx.update_columns(context_id: nil, context_type: nil)
gone = c1.group_categories.create!(name: "Gone Context")
gone.update_columns(context_id: 999_999)
low = c1.group_categories.create!(name: "Low Limit")
low.update_columns(group_limit: 1)
puts({ root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, stu_p: stu_p.id, out_p: out_p.id,
       c1: c1.id, c2: c2.id, set_a: set_a.id, set_b: set_b.id, nc: nc.id, acct_cat: acct_cat.id,
       tags: tags.id, noctx: noctx.id, gone: gone.id, low: low.id }.to_json)
