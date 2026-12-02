# frozen_string_literal: true

# Seeds canvas_test_4 for Area D (assignments, assignment_groups, learning_object_dates blueprint fallbacks).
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

mg1 = master.assignment_groups.create!(name: "Master Group 1", group_weight: 50)
cg1 = child.assignment_groups.create!(name: "Child Group Locked", group_weight: 50)
link_bp(tpl, sub, mg1, cg1, { content: true })

mg2 = master.assignment_groups.create!(name: "Master Group 2", group_weight: 50)
cg2 = child.assignment_groups.create!(name: "Child Group Unlocked", group_weight: 50)
link_bp(tpl, sub, mg2, cg2, {})

ma_locked = master.assignments.create!(title: "Locked Asg", description: "<p>lock</p>", points_possible: 10, assignment_group: mg1, workflow_state: "published")
ca_locked = child.assignments.create!(title: "Locked Asg", description: "<p>lock</p>", points_possible: 10, assignment_group: cg1, workflow_state: "published")
link_bp(tpl, sub, ma_locked, ca_locked, { content: true, points: true, due_dates: true, availability_dates: true })

ma_content = master.assignments.create!(title: "Content Only Asg", description: "<p>c</p>", points_possible: 10, assignment_group: mg1, workflow_state: "published")
ca_content = child.assignments.create!(title: "Content Only Asg", description: "<p>c</p>", points_possible: 10, assignment_group: cg1, workflow_state: "published")
link_bp(tpl, sub, ma_content, ca_content, { content: true })

ma_unlocked = master.assignments.create!(title: "Unlocked Asg", description: "<p>u</p>", points_possible: 10, assignment_group: mg1, workflow_state: "published")
ca_unlocked = child.assignments.create!(title: "Unlocked Asg", description: "<p>u</p>", points_possible: 10, assignment_group: cg1, workflow_state: "published")
link_bp(tpl, sub, ma_unlocked, ca_unlocked, {})

ma_del = master.assignments.create!(title: "Del Unlocked Asg", description: "<p>d</p>", points_possible: 10, assignment_group: mg1, workflow_state: "published")
ca_del = child.assignments.create!(title: "Del Unlocked Asg", description: "<p>d</p>", points_possible: 10, assignment_group: cg1, workflow_state: "published")
link_bp(tpl, sub, ma_del, ca_del, {})

# WikiPage & DiscussionTopic for learning_object_dates
mp_dates = master.wiki_pages.create!(title: "BP Page Dates", body: "<p>p</p>", workflow_state: "active")
cp_dates = child.wiki_pages.create!(title: "BP Page Dates", body: "<p>p</p>", workflow_state: "active")
link_bp(tpl, sub, mp_dates, cp_dates, { availability_dates: true })

mp_dates_u = master.wiki_pages.create!(title: "BP Page Dates Unlocked", body: "<p>p</p>", workflow_state: "active")
cp_dates_u = child.wiki_pages.create!(title: "BP Page Dates Unlocked", body: "<p>p</p>", workflow_state: "active")
link_bp(tpl, sub, mp_dates_u, cp_dates_u, {})

mt_dates = master.discussion_topics.create!(title: "BP Disc Dates", message: "<p>d</p>", workflow_state: "active")
ct_dates = child.discussion_topics.create!(title: "BP Disc Dates", message: "<p>d</p>", workflow_state: "active")
link_bp(tpl, sub, mt_dates, ct_dates, { availability_dates: true })

mt_dates_u = master.discussion_topics.create!(title: "BP Disc Dates Unlocked", message: "<p>d</p>", workflow_state: "active")
ct_dates_u = child.discussion_topics.create!(title: "BP Disc Dates Unlocked", message: "<p>d</p>", workflow_state: "active")
link_bp(tpl, sub, mt_dates_u, ct_dates_u, {})

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  cg1_id: cg1.id,
  cg2_id: cg2.id,
  ca_locked_id: ca_locked.id,
  ca_content_id: ca_content.id,
  ca_unlocked_id: ca_unlocked.id,
  ca_del_id: ca_del.id,
  cp_dates_id: cp_dates.id,
  cp_dates_u_id: cp_dates_u.id,
  ct_dates_id: ct_dates.id,
  ct_dates_u_id: ct_dates_u.id,
})
