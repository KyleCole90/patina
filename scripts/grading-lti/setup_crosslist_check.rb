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

root = Account.default
sub_acct = root.sub_accounts.create!(name: "Crosslist Sub")
course = root.courses.create!(name: "XL Source Course", workflow_state: "available")
section = course.course_sections.create!(name: "XL Section 1")
dest_sis = "xl_dest_sis"
dest = sub_acct.courses.create!(name: "XL Dest Course", workflow_state: "available", sis_source_id: dest_sis)

bp = root.courses.create!(name: "XL Blueprint", workflow_state: "available")
MasterCourses::MasterTemplate.set_as_master_course(bp)

def mk_user(name, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root)
  [u, p.id]
end

admin, admin_p = mk_user("XL Admin", root)
root.account_users.create!(user: admin)
teacher, teacher_p = mk_user("XL Teacher", root)
course.enroll_teacher(teacher, enrollment_state: "active")
student, student_p = mk_user("XL Student", root)
course.enroll_student(student, enrollment_state: "active")

puts({
  root_id: root.id,
  course_id: course.id,
  section_id: section.id,
  dest_id: dest.id,
  dest_sis:,
  bp_id: bp.id,
  admin_p:,
  teacher_p:,
  student_p:,
}.to_json)
