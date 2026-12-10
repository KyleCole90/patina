# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Wave 21 accounts-shell Gate 1.
# Prints one JSON line with ids.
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
sa = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, tz = nil)
  u = User.create!(name:, sortable_name: name, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p.id]
end

out = { root: root.id, site_admin: sa.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
sa.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Alpha Student")
student2, out[:student2_p] = make_user(root, "Zeta Student")
observer, out[:observer_p] = make_user(root, "Observer One")
outsider, out[:outsider_p] = make_user(root, "Outsider One")
out[:student_id] = student.id
out[:student2_id] = student2.id
out[:observer_id] = observer.id

sub = root.sub_accounts.create!(name: "Sub One")
out[:sub] = sub.id
k5_sub = root.sub_accounts.create!(name: "K5 Sub")
K5::EnablementService.new(k5_sub).set_k5_settings(true, true)
k5_sub.save!
out[:k5_sub] = k5_sub.id

c = sub.courses.create!(name: "Some Course", workflow_state: "available")
out[:course] = c.id
c.enroll_teacher(teacher, enrollment_state: "active")
e_stu = c.enroll_student(student, enrollment_state: "active")
oe1 = c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe1.update!(associated_user_id: student.id)
e_del = c.enroll_student(outsider, enrollment_state: "deleted")
out[:active_enr_uuid] = e_stu.uuid
out[:deleted_enr_uuid] = e_del.uuid

k5_c = k5_sub.courses.create!(name: "K5 Course", workflow_state: "available")
out[:k5_course] = k5_c.id
k5_c.enroll_student(student2, enrollment_state: "active")
oe2 = k5_c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe2.update!(associated_user_id: student2.id)

asg1 = c.assignments.create!(title: "Asg One", workflow_state: "published", post_to_sis: true, due_at: Time.utc(2026, 5, 10, 12, 0, 0))
asg2 = c.assignments.create!(title: "Asg Two", workflow_state: "published", post_to_sis: true, due_at: Time.utc(2026, 6, 15, 12, 0, 0))
out[:asg] = asg1.id
out[:asg2] = asg2.id

gpg = c.grading_period_groups.create!(title: "Course GPG")
gp = gpg.grading_periods.create!(title: "May GP", start_date: Time.utc(2026, 5, 1), end_date: Time.utc(2026, 5, 31, 23, 59, 59))
out[:gp] = gp.id

dt = c.discussion_topics.create!(title: "Topic One", message: "Hello", user: teacher)
out[:topic] = dt.id

g = c.groups.create!(name: "Group One")
g.add_user(student)
g.add_user(teacher)
out[:group] = g.id

# Course 2 with inherited term grading period
term = root.enrollment_terms.create!(name: "Spring Term")
tgpg = root.grading_period_groups.create!(title: "Account GPG")
tgpg.enrollment_terms << term
tgp = tgpg.grading_periods.create!(title: "Term May GP", start_date: Time.utc(2026, 5, 1), end_date: Time.utc(2026, 5, 31, 23, 59, 59))
c2 = root.courses.create!(name: "Term Course", workflow_state: "available", enrollment_term: term)
c2.enroll_teacher(teacher, enrollment_state: "active")
asg3 = c2.assignments.create!(title: "Term Asg", workflow_state: "published", post_to_sis: true, due_at: Time.utc(2026, 5, 15, 12, 0, 0))
out[:course2] = c2.id
out[:term_gp] = tgp.id
out[:asg3] = asg3.id

puts out.to_json
