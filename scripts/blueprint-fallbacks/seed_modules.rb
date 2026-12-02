# frozen_string_literal: true

# Seeds canvas_test_4 for Area E (modules & module items blueprint child restrictions).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Account.site_admin(force_create: true)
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
master = root.courses.create!(name: "Master", workflow_state: "available", enrollment_term: term)
child = root.courses.create!(name: "Child", workflow_state: "available", enrollment_term: term)
other = root.courses.create!(name: "Other", workflow_state: "available", enrollment_term: term)

master.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_student(student, enrollment_state: "active")
other.enroll_teacher(outsider, enrollment_state: "active")

tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
sub = tpl.add_child_course!(child)

def link_bp(tpl, sub, m_obj, c_obj, restrictions)
  mct = tpl.content_tag_for(m_obj)
  mct.update!(restrictions:)
  c_obj.update_columns(migration_id: mct.migration_id)
  sub.content_tag_for(c_obj)
end

mm1 = master.context_modules.create!(name: "Master Mod 1", workflow_state: "active")
cm1 = child.context_modules.create!(name: "Child Mod 1", workflow_state: "active")
link_bp(tpl, sub, mm1, cm1, {})

mm2 = master.context_modules.create!(name: "Master Mod 2", workflow_state: "active")
cm2 = child.context_modules.create!(name: "Child Mod 2", workflow_state: "active")
link_bp(tpl, sub, mm2, cm2, { settings: true })

ma_locked = master.assignments.create!(title: "Locked Item Asg", workflow_state: "published")
ca_locked = child.assignments.create!(title: "Locked Item Asg", workflow_state: "published")
link_bp(tpl, sub, ma_locked, ca_locked, { content: true })

ma_unlocked = master.assignments.create!(title: "Unlocked Item Asg", workflow_state: "published")
ca_unlocked = child.assignments.create!(title: "Unlocked Item Asg", workflow_state: "published")
link_bp(tpl, sub, ma_unlocked, ca_unlocked, {})

ct_locked = cm1.add_item(type: "assignment", id: ca_locked.id)
ct_unlocked = cm1.add_item(type: "assignment", id: ca_unlocked.id)
mm1.add_item(type: "assignment", id: ma_unlocked.id)

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  cm1_id: cm1.id,
  cm2_id: cm2.id,
  ct_locked_id: ct_locked.id,
  ct_unlocked_id: ct_unlocked.id,
})
