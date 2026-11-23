# Runs under `rails runner` (test env) for http_diff.py. Empties the slot's
# test DB, then builds accounts, users, courses, grading standards and
# grading period sets like the grading specs do, and prints ids as JSON.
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

site_admin = Account.site_admin
root = Account.default
sub = root.sub_accounts.create!(name: "sub", root_account: root)
term = root.enrollment_terms.create!(name: "Fall")
term2 = root.enrollment_terms.create!(name: "Spring")
course = Course.create!(account: sub, root_account: root, name: "c", workflow_state: "available", enrollment_term: term)
plain = Course.create!(account: root, root_account: root, name: "plain", workflow_state: "available")
legacy = Course.create!(account: root, root_account: root, name: "legacy", workflow_state: "available", enrollment_term: term2)

def user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p, u.access_tokens.create!(purpose: "test").full_token]
end
admin, admin_p, admin_tok = user("admin")
root.account_users.create!(user: admin)
subadmin, subadmin_p, subadmin_tok = user("subadmin")
sub.account_users.create!(user: subadmin)
teacher, teacher_p, teacher_tok = user("teacher")
[course, plain, legacy].each { |c| c.enroll_teacher(teacher, enrollment_state: "active") }
student, student_p, student_tok = user("student")
[course, plain, legacy].each { |c| c.enroll_student(student, enrollment_state: "active") }
outsider, outsider_p, outsider_tok = user("outsider")

std = ->(ctx, title, extra = {}) { GradingStandard.create!({ context: ctx, title:, data: GradingStandard.default_grading_scheme }.merge(extra)) }
root_std = std.(root, "Root Scheme")
zeta = std.(root, "zeta root", data: { "Pass" => 0.5, "Fail" => 0.0 })
points = std.(root, "Points", points_based: true, scaling_factor: 4.0, data: { "A" => 0.9, "B" => 0.75, "F" => 0.0 })
sub_std = std.(sub, "Sub Scheme")
course_std = std.(course, "Course Scheme", data: { "Great" => 0.8, "Okay" => 0.4, "Bad" => 0.0 })
archived = std.(course, "Old Course Scheme")
archived.archive!
deleted = std.(course, "Gone")
deleted.destroy
used = std.(course, "Used Scheme")
a = course.assignments.create!(title: "graded", grading_type: "letter_grade", grading_standard: used, points_possible: 10)
a.grade_student(student, grade: "A", grader: teacher)
plain_std = std.(plain, "plain scheme")
plain.update!(grading_standard: plain_std)
root.update!(grading_standard_id: root_std.id) if root.respond_to?(:grading_standard_id=)

set = GradingPeriodGroup.create!(title: "Year", root_account: root, weighted: true)
term.update!(grading_period_group: set)
now = Time.zone.now
gp1 = set.grading_periods.create!(title: "Q1", start_date: now - 60.days, end_date: now - 10.days, close_date: now - 5.days, weight: 40)
gp2 = set.grading_periods.create!(title: "Q2", start_date: now - 10.days, end_date: now + 30.days, close_date: now + 35.days, weight: 60)
gone = set.grading_periods.create!(title: "Q0", start_date: now - 400.days, end_date: now - 300.days)
gone.destroy
empty_set = GradingPeriodGroup.create!(title: "Empty", root_account: root)
cgroup = GradingPeriodGroup.create!(course: legacy)
lp = cgroup.grading_periods.create!(title: "Legacy", start_date: now - 5.days, end_date: now + 5.days)

puts JSON.generate({
                     site_admin: site_admin.id, root: root.id, sub: sub.id,
                     course: course.id, plain: plain.id, legacy: legacy.id, assignment: a.id,
                     tokens: { admin: admin_tok, subadmin: subadmin_tok, teacher: teacher_tok, student: student_tok, outsider: outsider_tok },
                     pseudonyms: { admin: admin_p.id, subadmin: subadmin_p.id, teacher: teacher_p.id, student: student_p.id, outsider: outsider_p.id },
                     standards: { root: root_std.id, zeta: zeta.id, points: points.id, sub: sub_std.id, course: course_std.id, archived: archived.id,
                                  deleted: deleted.id, used: used.id, plain: plain_std.id },
                     sets: { year: set.id, empty: empty_set.id, course_group: cgroup.id },
                     periods: { q1: gp1.id, q2: gp2.id, gone: gone.id, legacy: lp.id },
                     terms: { fall: term.id, spring: term2.id }
                   })
