# frozen_string_literal: true

# Seeds canvas_test_4 for Area F (courses#show wiki master course + courses#update blueprint fallbacks).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!
conn.execute(<<~SQL)
  CREATE TABLE IF NOT EXISTS public.auditor_course_records_2026_5 (
    LIKE public.auditor_course_records INCLUDING ALL,
    CHECK (created_at >= '2026-05-01 00:00:00'::timestamp without time zone AND created_at < '2026-06-01 00:00:00'::timestamp without time zone)
  ) INHERITS (public.auditor_course_records)
SQL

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
observer, observer_tok, observer_p = make_user(root, dev_key, "Observer")
outsider, outsider_tok, outsider_p = make_user(root, dev_key, "Outsider")

term = root.enrollment_terms.create!(name: "T", workflow_state: "active")

# Master course (wiki front page, unpublished for offer test later, with synced tag)
master = root.courses.create!(name: "Master", workflow_state: "available", enrollment_term: term)
master_fp = master.wiki_pages.create!(title: "Front Page", body: "<p>Master Home</p>", workflow_state: "active")
master_fp.set_as_front_page!
master.reload.update!(default_view: "wiki")
tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
m_tag = tpl.content_tag_for(master_fp)
m_tag.update!(use_default_restrictions: true, restrictions: { content: true })
m_asg = master.assignments.create!(title: "Master Asg", workflow_state: "published")
m_asg_tag = tpl.content_tag_for(m_asg)
m_asg_tag.update!(use_default_restrictions: true, restrictions: { content: true })

# Child course with syllabus_master_template_id & child content tag
child = root.courses.create!(name: "Child", workflow_state: "available", enrollment_term: term, syllabus_body: "<p>Old Syllabus</p>")
child_fp = child.wiki_pages.create!(title: "Front Page", body: "<p>Child Home</p>", workflow_state: "active")
child_fp.set_as_front_page!
child.reload.update!(default_view: "wiki")
sub = tpl.add_child_course!(child)
child_fp.update_columns(migration_id: m_tag.migration_id)
sub.content_tag_for(child_fp)
sub.content_tag_for(child)

# Second master course (unpublished) for offer test & destroy_subscriptions test
master_unpub = root.courses.create!(name: "Master Unpub", workflow_state: "created", enrollment_term: term)
tpl2 = MasterCourses::MasterTemplate.set_as_master_course(master_unpub)
child2 = root.courses.create!(name: "Child2", workflow_state: "available", enrollment_term: term)
sub2 = tpl2.add_child_course!(child2)
m2_asg = master_unpub.assignments.create!(title: "M2 Asg", workflow_state: "published")
m2_tag = tpl2.content_tag_for(m2_asg)
c2_asg = child2.assignments.create!(title: "C2 Asg", workflow_state: "published")
c2_asg.update_columns(migration_id: m2_tag.migration_id)
sub2.content_tag_for(c2_asg)

# Third master course (unpublished) for mixed-event offer test
master_mixed = root.courses.create!(name: "Master Mixed", workflow_state: "created", enrollment_term: term)
MasterCourses::MasterTemplate.set_as_master_course(master_mixed)

# Courses ineligible for blueprint: with student, with observer
c_student = root.courses.create!(name: "With Student", workflow_state: "available", enrollment_term: term)
c_student.enroll_student(student, enrollment_state: "active")
c_observer = root.courses.create!(name: "With Observer", workflow_state: "available", enrollment_term: term)
c_observer.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")

other = root.courses.create!(name: "Other", workflow_state: "available", enrollment_term: term)
[master, child, master_unpub, master_mixed, c_student, c_observer].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
end
child.enroll_student(student, enrollment_state: "active")
other.enroll_teacher(outsider, enrollment_state: "active")

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  master_unpub_id: master_unpub.id,
  master_mixed_id: master_mixed.id,
  c_student_id: c_student.id,
  c_observer_id: c_observer.id,
})
