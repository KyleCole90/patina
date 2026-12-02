# frozen_string_literal: true
# Seeds canvas_test_4 for Area I: GraphQL GetModuleItemsQuery, DeleteOutcomeLinks, MasterCourses API.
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

master = Course.create!(name: "BP GraphQL Master", account: root, workflow_state: "available")
master.enroll_teacher(teacher, enrollment_state: "active")
tpl = MasterCourses::MasterTemplate.set_as_master_course(master)

child = Course.create!(name: "BP GraphQL Child", account: root, workflow_state: "available")
child.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_student(student, enrollment_state: "active")
sub = tpl.add_child_course!(child)

# Master course module + items
m_mod = master.context_modules.create!(name: "Master Module")
m_asgn = master.assignments.create!(title: "Master Asgn", points_possible: 10, workflow_state: "published")
m_asgn_tag = tpl.create_content_tag_for!(m_asgn, restrictions: { content: true, points: true })
m_mod.add_item(type: "assignment", id: m_asgn.id)

m_page = master.wiki_pages.create!(title: "Master Page", body: "body", workflow_state: "active")
m_page_tag = tpl.create_content_tag_for!(m_page, restrictions: { content: false })
m_mod.add_item(type: "wiki_page", id: m_page.id)

# Child course module + items
c_mod = child.context_modules.create!(name: "Child Module")
c_asgn = child.assignments.create!(title: "Child Asgn", points_possible: 10, workflow_state: "published", migration_id: m_asgn_tag.migration_id)
sub.create_content_tag_for!(c_asgn)
c_mod.add_item(type: "assignment", id: c_asgn.id)

c_page = child.wiki_pages.create!(title: "Child Page", body: "body", workflow_state: "active", migration_id: m_page_tag.migration_id)
sub.create_content_tag_for!(c_page)
c_mod.add_item(type: "wiki_page", id: c_page.id)

# Blueprint outcome in child course (unlocked vs locked)
m_out_unlocked = LearningOutcome.create!(title: "Master Outcome Unlocked", short_description: "MOU", context: master, workflow_state: "active")
m_out_u_tag = tpl.create_content_tag_for!(m_out_unlocked, restrictions: {})
c_out_unlocked = LearningOutcome.create!(title: "Child Outcome Unlocked", short_description: "COU", context: child, workflow_state: "active", migration_id: m_out_u_tag.migration_id)
c_out_u_tag = sub.create_content_tag_for!(c_out_unlocked)
c_out_u_link = child.root_outcome_group.add_outcome(c_out_unlocked)

m_out_locked = LearningOutcome.create!(title: "Master Outcome Locked", short_description: "MOL", context: master, workflow_state: "active")
m_out_l_tag = tpl.create_content_tag_for!(m_out_locked, restrictions: { state: true })
c_out_locked = LearningOutcome.create!(title: "Child Outcome Locked", short_description: "COL", context: child, workflow_state: "active", migration_id: m_out_l_tag.migration_id)
sub.create_content_tag_for!(c_out_locked)
c_out_l_link = child.root_outcome_group.add_outcome(c_out_locked)

# Valid blueprint migration & child import to test imports_index/show/details
mm = tpl.master_migrations.create!(user: teacher, workflow_state: "completed", comment: "Sync 1", export_results: {})
good_cm = child.content_migrations.create!(
  migration_type: "common_cartridge_importer",
  workflow_state: "imported"
)
good_cm.update_columns(
  migration_type: "master_course_import",
  child_subscription_id: sub.id,
  migration_settings: { master_migration_id: mm.id }
)

puts JSON.generate(
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  tpl_id: tpl.id,
  sub_id: sub.id,
  m_mod_id: m_mod.id,
  c_mod_id: c_mod.id,
  c_out_u_link_id: c_out_u_link.id,
  c_out_u_tag_id: c_out_u_tag.id,
  c_out_l_link_id: c_out_l_link.id,
  good_cm_id: good_cm.id
)
