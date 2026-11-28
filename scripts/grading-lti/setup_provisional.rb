# frozen_string_literal: true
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
course = root.courses.create!(name: "PV Course", workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
grader, grader_p = mk.("PV Grader")
course.enroll_teacher(grader, enrollment_state: "active")
final_grader, final_p = mk.("PV Final")
course.enroll_teacher(final_grader, enrollment_state: "active")
_other, other_p = mk.("PV Other")
course.enroll_teacher(_other, enrollment_state: "active")
_student, student_p = mk.("PV Learner")
course.enroll_student(_student, enrollment_state: "active")
twins = %w[r u].to_h do |t|
  s, = mk.("PV Student #{t}")
  course.enroll_student(s, enrollment_state: "active")
  [t, s.id]
end
asg = course.assignments.create!(title: "PV Moderated", points_possible: 10, moderated_grading: true,
                                 grader_count: 1, final_grader: final_grader, submission_types: "online_text_entry")
pct = course.assignments.create!(title: "PV Percent", points_possible: 10, grading_type: "percent", moderated_grading: true,
                                 grader_count: 2, final_grader: final_grader, submission_types: "online_text_entry")
adm, adm_p = mk.("PV Admin")
root.account_users.create!(user: adm)
g2, = mk.("PV Grader Two")
course.enroll_teacher(g2, enrollment_state: "active")
g3, = mk.("PV Grader Three")
course.enroll_teacher(g3, enrollment_state: "active")
full = course.assignments.create!(title: "PV Full", points_possible: 15, moderated_grading: true, anonymous_grading: true,
                                  grader_count: 2, final_grader: final_grader, submission_types: "online_text_entry")
twins.each_value do |sid|
  st = User.find(sid)
  full.grade_student(st, grade: "2", grader: g2, provisional: true)
  full.grade_student(st, grade: "3", grader: g3, provisional: true)
end
anon = twins.transform_values { |sid| full.submission_for_student_id(sid).anonymous_id }
puts({ full_id: full.id, anon:, admin_p: adm_p, root_id: root.id, course_id: course.id, grader_p:, final_p:, other_p:, student_p:, twins:, asg_id: asg.id, pct_id: pct.id }.to_json)
