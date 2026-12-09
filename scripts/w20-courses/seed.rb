# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w20-courses gate 1. Prints one JSON line of ids.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
outsider, outsider_p = make_user(root, "Out Sider")

sub = root.sub_accounts.create!(name: "Sub")
course = sub.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
student_e = course.enroll_student(student, enrollment_state: "active")
section = course.default_section
section2 = course.course_sections.create!(name: "Second")

hidden = root.courses.create!(name: "Hidden People", workflow_state: "available")
hidden.tab_configuration = [{ id: Course::TAB_PEOPLE, hidden: true }]
hidden.save!
hidden.enroll_student(student, enrollment_state: "active")
hidden.enroll_teacher(teacher, enrollment_state: "active")

# a section of course cross-listed into hidden
section3 = course.course_sections.create!(name: "Third")
section3.crosslist_to_course(hidden)

# a public course for anonymous reads
public_course = root.courses.create!(name: "Public One", workflow_state: "available", is_public: true)

puts({
  root: root.id, sub: sub.id, course: course.id, hidden: hidden.id, public: public_course.id,
  section: section.id, section2: section2.id, section3: section3.id, student_e: student_e.id,
  admin: admin.id, teacher: teacher.id, student: student.id, outsider: outsider.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id,
}.to_json)
