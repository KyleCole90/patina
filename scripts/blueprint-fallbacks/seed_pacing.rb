# frozen_string_literal: true

# Seeds canvas_test_4 for Area G (course_paces blueprint index_page + child update/destroy).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

site_admin = Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
dev_key = DeveloperKey.default

def make_user(root, dev_key, name)
  u = User.create!(name:, sortable_name: name, short_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", "")}@example.com",
                           password: "password123", password_confirmation: "password123", workflow_state: "active")
  [u, u.access_tokens.create!(purpose: "bp", root_account: root, developer_key: dev_key).full_token, p.id]
end

admin, admin_tok, admin_p = make_user(root, dev_key, "Admin")
root.account_users.create!(user: admin)
teacher, teacher_tok, teacher_p = make_user(root, dev_key, "Teacher")
student, student_tok, student_p = make_user(root, dev_key, "Student")
outsider, outsider_tok, outsider_p = make_user(root, dev_key, "Outsider")

term = root.enrollment_terms.create!(name: "T", workflow_state: "active")
master = root.courses.create!(name: "Master Paced", workflow_state: "available", enrollment_term: term, enable_course_paces: true)
child = root.courses.create!(name: "Child Paced", workflow_state: "available", enrollment_term: term, enable_course_paces: true)
other = root.courses.create!(name: "Other", workflow_state: "available", enrollment_term: term)

master.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_student(student, enrollment_state: "active")
other.enroll_teacher(outsider, enrollment_state: "active")

tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
sub = tpl.add_child_course!(child)

# Add module + assignment to child so course_pace_module_items can be updated
cm = child.context_modules.create!(name: "M1", workflow_state: "active")
asg = child.assignments.create!(title: "A1", workflow_state: "published")
tag = cm.add_item(type: "assignment", id: asg.id)

mp_primary = master.course_paces.create!(workflow_state: "unpublished", exclude_weekends: false)
mct_primary = tpl.content_tag_for(mp_primary)
mct_primary.update!(restrictions: { settings: true })

cp_locked = child.course_paces.create!(workflow_state: "unpublished", exclude_weekends: false)
cp_locked.update_columns(migration_id: mct_primary.migration_id)
sub.content_tag_for(cp_locked)

msec1 = master.course_sections.create!(name: "MSec 1")
sec = child.course_sections.create!(name: "Sec 1")
mp_sec = master.course_paces.create!(course_section: msec1, workflow_state: "unpublished", exclude_weekends: false)
mct_sec = tpl.content_tag_for(mp_sec)
mct_sec.update!(restrictions: {})

cp_unlocked = child.course_paces.create!(course_section: sec, workflow_state: "unpublished", exclude_weekends: false)
cp_unlocked.update_columns(migration_id: mct_sec.migration_id)
sub.content_tag_for(cp_unlocked)
cpmi = cp_unlocked.course_pace_module_items.create!(module_item: tag, duration: 2)

msec2 = master.course_sections.create!(name: "MSec 2")
sec2 = child.course_sections.create!(name: "Sec 2")
mp_del = master.course_paces.create!(course_section: msec2, workflow_state: "unpublished", exclude_weekends: false)
mct_del = tpl.content_tag_for(mp_del)
mct_del.update!(restrictions: {})
cp_del = child.course_paces.create!(course_section: sec2, workflow_state: "unpublished", exclude_weekends: false)
cp_del.update_columns(migration_id: mct_del.migration_id)
sub.content_tag_for(cp_del)

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  cp_locked_id: cp_locked.id,
  cp_unlocked_id: cp_unlocked.id,
  cp_del_id: cp_del.id,
  cpmi_id: cpmi.id,
  tag_id: tag.id,
})
