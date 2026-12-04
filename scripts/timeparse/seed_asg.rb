# frozen_string_literal: true

# Gate 1 seed for assignment API create and update in non-UTC zones. root has no
# default zone; root2 defaults to America/New_York. c_ny is in America/New_York;
# c_den has no zone (root2's). Each course has a1 (plain) and a2 (all day, edited in Auckland).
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
root2 = Account.create!(name: "Root Two", default_time_zone: "America/New_York")

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

tutc, tutc_p = make_user(root, "Teacher Utc")
tden, tden_p = make_user(root, "Teacher Denver", "America/Denver")
tak, tak_p = make_user(root, "Teacher Auckland", "Auckland")
t2, t2_p = make_user(root2, "Teacher Root Two")
stu, stu_p = make_user(root, "Student One")
out = { root: root.id, root2: root2.id, tutc_p: tutc_p.id, tden_p: tden_p.id, tak_p: tak_p.id, t2_p: t2_p.id, stu_p: stu_p.id }
[[root, "c_utc", nil], [root, "c_ny", "America/New_York"], [root2, "c_den", nil]].each do |acct, key, tz|
  c = acct.courses.create!(name: key, workflow_state: "available", time_zone: tz)
  (acct == root ? [tutc, tden, tak] : [t2]).each { |t| c.enroll_teacher(t, enrollment_state: "active") }
  c.enroll_student(stu, enrollment_state: "active") if acct == root
  a1 = c.assignments.create!(title: "A1", due_at: Time.utc(2026, 3, 1, 18), points_possible: 10, workflow_state: "published")
  a2 = Time.use_zone("Auckland") do
    c.assignments.create!(title: "A2", due_at: Time.zone.parse("2026-03-10 23:59"), points_possible: 5, workflow_state: "published")
  end
  a2.update_columns(time_zone_edited: "Auckland")
  out[key] = c.id
  out["#{key}_a1"] = a1.id
  out["#{key}_a2"] = a2.id
end
puts out.to_json
