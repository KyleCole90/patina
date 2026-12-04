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
_out, out_p = make_user(root, "Outsider One")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
# a course set (legacy) with two periods
cg = GradingPeriodGroup.create!(course: c1, title: "Course Set")
cp1 = cg.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 1), close_date: Time.utc(2026, 3, 1))
cp2 = cg.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 3, 1), end_date: Time.utc(2026, 6, 1), close_date: Time.utc(2026, 6, 1))
# an account set with two periods
ag = root.grading_period_groups.create!(title: "Acct Set", weighted: true)
ap1 = ag.grading_periods.create!(title: "T1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 1), close_date: Time.utc(2026, 3, 5), weight: 40)
ap2 = ag.grading_periods.create!(title: "T2", start_date: Time.utc(2026, 3, 1), end_date: Time.utc(2026, 6, 1), close_date: Time.utc(2026, 6, 5), weight: 60)
puts({ root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, out_p: out_p.id, c1: c1.id,
       cg: cg.id, cp1: cp1.id, cp2: cp2.id, ag: ag.id, ap1: ap1.id, ap2: ap2.id }.to_json)
