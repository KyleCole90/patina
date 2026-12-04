# frozen_string_literal: true

# Gate 1 seed for set_course_timetable in non-UTC zones. root has no
# default zone; root2 defaults to America/New_York. The courses span the
# March DST change; c_ny is in America/New_York, c_den has no zone (root2's).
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

c_ny = root.courses.create!(name: "NY", workflow_state: "available", time_zone: "America/New_York",
                            start_at: Time.utc(2026, 3, 1, 15), conclude_at: Time.utc(2026, 3, 20, 4))
c_utc = root.courses.create!(name: "UTC", workflow_state: "available",
                             start_at: Time.utc(2026, 10, 20), conclude_at: Time.utc(2026, 11, 10))
c_den = root2.courses.create!(name: "Root2", workflow_state: "available",
                              start_at: Time.utc(2026, 3, 1, 5), conclude_at: Time.utc(2026, 3, 20, 4))
sec = c_ny.course_sections.create!(name: "Sec", start_at: Time.utc(2026, 3, 6), end_at: Time.utc(2026, 3, 12, 23))
[c_ny, c_utc].each do |c|
  [tutc, tden, tak].each { |t| c.enroll_teacher(t, enrollment_state: "active") }
  c.enroll_student(stu, enrollment_state: "active")
end
c_den.enroll_teacher(t2, enrollment_state: "active")

puts({ root: root.id, root2: root2.id, c_ny: c_ny.id, c_utc: c_utc.id, c_den: c_den.id, sec: sec.id,
       tutc_p: tutc_p.id, tden_p: tden_p.id, tak_p: tak_p.id, t2_p: t2_p.id, stu_p: stu_p.id }.to_json)
