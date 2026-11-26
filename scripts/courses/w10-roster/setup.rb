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

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin Roster", admin: true)
teacher = mk_user(root, "Teacher Roster")
student = mk_user(root, "Student Roster")
outsider = mk_user(root, "Outsider Roster")

# 1. Blueprint master course
c_bp = Course.create!(name: "Blueprint Roster", course_code: "BP101", account: root, root_account: root, workflow_state: "available")
MasterCourses::MasterTemplate.set_as_master_course(c_bp)
c_bp.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")

# 2. Concluded course
c_conc = Course.create!(name: "Concluded Roster", course_code: "CONC101", account: root, root_account: root, workflow_state: "completed")
c_conc.enroll_teacher(User.find(teacher[:id]), enrollment_state: "completed")
c_conc.enroll_student(User.find(student[:id]), enrollment_state: "completed")

# 3. Date-restricted future end date (not yet concluded)
c_dates = Course.create!(name: "Date Restricted", course_code: "DR101", account: root, root_account: root,
                         workflow_state: "available", restrict_enrollments_to_course_dates: true,
                         start_at: 2.days.ago, conclude_at: 30.days.from_now)
c_dates.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c_dates.enroll_student(User.find(student[:id]), enrollment_state: "active")

puts({ users: { admin:, teacher:, student:, outsider: }, c_bp: c_bp.id, c_conc: c_conc.id, c_dates: c_dates.id }.to_json)
