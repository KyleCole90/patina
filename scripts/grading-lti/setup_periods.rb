# Runs under `rails runner` (test env) for http_diff_periods.py. Empties the
# slot's test DB, then builds courses with course-level, term-level
# (weighted) and no grading periods, students with period scores, and
# prints ids and tokens as JSON.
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
def user(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, u.access_tokens.create!(purpose: "test").full_token]
end
admin, admin_tok = user("admin")
root.account_users.create!(user: admin)
teacher, teacher_tok = user("teacher")
student, student_tok = user("student")
outsider, outsider_tok = user("outsider")

now = Time.zone.now
term = root.enrollment_terms.create!(name: "Weighted")
tgroup = root.grading_period_groups.create!(title: "term set", weighted: true, display_totals_for_all_grading_periods: true)
tgroup.enrollment_terms << term
c1 = Course.create!(account: root, name: "course periods", workflow_state: "available")
c2 = Course.create!(account: root, name: "term periods", workflow_state: "available", enrollment_term: term)
c3 = Course.create!(account: root, name: "no periods", workflow_state: "available")
c4 = Course.create!(account: root, name: "deleted current", workflow_state: "available")
cgroup = c1.grading_period_groups.create!(title: "course set")
p_old = cgroup.grading_periods.create!(title: "old", start_date: now - 60.days, end_date: now - 30.days)
p_cur = cgroup.grading_periods.create!(title: "current period", start_date: now - 10.days, end_date: now + 10.days)
cgroup.grading_periods.create!(title: "future", start_date: now + 20.days, end_date: now + 50.days)
t_cur = tgroup.grading_periods.create!(title: "term current", start_date: now - 5.days, end_date: now + 5.days, weight: 50)
g4 = c4.grading_period_groups.create!(title: "c4 set")
g4.grading_periods.create!(title: "gone", start_date: now - 5.days, end_date: now + 5.days).destroy

scores = {}
[c1, c2, c3, c4].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  e = c.enroll_student(student, enrollment_state: "active")
  scores[c.id] = e.id
end
Score.where(enrollment_id: scores.values).delete_all
e1, e2 = scores[c1.id], scores[c2.id]
Score.create!(enrollment_id: e1, course_score: true, current_score: 88.5, final_score: 70, unposted_current_score: 90, unposted_final_score: 71)
Score.create!(enrollment_id: e1, grading_period_id: p_cur.id, current_score: 90, final_score: 45, unposted_current_score: 91, unposted_final_score: 46)
Score.create!(enrollment_id: e1, grading_period_id: p_old.id, current_score: 10, final_score: 10)
Score.create!(enrollment_id: e2, course_score: true, current_score: 60, final_score: 50)
Score.create!(enrollment_id: e2, grading_period_id: t_cur.id, current_score: 75.25, final_score: nil, unposted_current_score: 80)

puts({
  courses: [c1.id, c2.id, c3.id, c4.id],
  tokens: { admin: admin_tok, teacher: teacher_tok, student: student_tok, outsider: outsider_tok }
}.to_json)
