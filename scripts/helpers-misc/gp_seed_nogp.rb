# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the helpers-misc grading period cases:
# a course on a term grading period group and one with its own group,
# each with a closed and an open period (test clock 2026-05-04).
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
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

out = { root: root.id }
admin, ap = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, tp = make_user(root, "Teacher One")
s1, s1p = make_user(root, "Student One")
s2, s2p = make_user(root, "Student Two")
outsider, op = make_user(root, "Out Sider")
out.merge!(admin_p: ap.id, teacher_p: tp.id, s1_p: s1p.id, s2_p: s2p.id, outsider_p: op.id)

def periods(group)
  group.grading_periods.create!(title: "Closed", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 1), close_date: Time.utc(2026, 3, 5))
  group.grading_periods.create!(title: "Open", start_date: Time.utc(2026, 3, 1), end_date: Time.utc(2026, 8, 1), close_date: Time.utc(2026, 8, 5))
end

term = root.enrollment_terms.create!(name: "Term GP")
tgroup = root.grading_period_groups.create!(title: "Term Group")
# tgroup.enrollment_terms << term
# periods(tgroup)

term_course = root.courses.create!(name: "Term GP Course", workflow_state: "available", enrollment_term: term)
own_course = root.courses.create!(name: "Own GP Course", workflow_state: "available")
# cgroup = GradingPeriodGroup.create!(title: "Course Group", course: own_course)
# periods(cgroup)
[term_course, own_course].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active")
end
# term_course: g1 holds a published assignment due in the closed period,
# g2 one due in the open period, g3 nothing
g1 = term_course.assignment_groups.create!(name: "G1", group_weight: 10)
g2 = term_course.assignment_groups.create!(name: "G2", group_weight: 20)
g3 = term_course.assignment_groups.create!(name: "G3")
closed_asg = term_course.assignments.create!(title: "Closed A", assignment_group: g1, due_at: Time.utc(2026, 2, 10, 12), points_possible: 10, workflow_state: "published")
open_asg = term_course.assignments.create!(title: "Open A", assignment_group: g2, due_at: Time.utc(2026, 5, 10, 12), points_possible: 10, workflow_state: "published")
# the runner's clock is past both periods, so grade around the check
{ closed_asg => 7, open_asg => 9 }.each do |a, score|
  a.submissions.where(user: s1).update_all(score:, grade: score.to_s, workflow_state: "graded", graded_at: Time.utc(2026, 4, 1))
end
term_course.recompute_student_scores_without_send_later
out.merge!(g1: g1.id, g2: g2.id, g3: g3.id, closed_asg: closed_asg.id, open_asg: open_asg.id)
out[:term_course] = term_course.id
out[:own_course] = own_course.id

puts out.to_json
