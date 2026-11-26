# Runs under `rails runner` (test env) for http_diff_rubric_alignment.py.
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
def mk_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
teacher, teacher_p = mk_user("teacher")
student, student_p = mk_user("student")
outsider, outsider_p = mk_user("outsider")

course = Course.create!(name: "Outcome Align Course", course_code: "OA1", account: root, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

outcome = course.learning_outcomes.create!(short_description: "Align Outcome")
course.root_outcome_group.add_outcome(outcome)
rubric = course.rubrics.create!(
  title: "Aligned Rubric",
  points_possible: 5,
  data: [{ id: "c1", description: "Crit 1", points: 5, learning_outcome_id: outcome.id, ratings: [{ id: "r1", description: "Full", points: 5 }] }]
)
assignment = course.assignments.create!(title: "Aligned Asg", points_possible: 5, workflow_state: "published")
assoc = rubric.associate_with(assignment, course, purpose: "grading", use_for_grading: true)
sub = assignment.submit_homework(student, submission_type: "online_text_entry", body: "hi")
assoc.assess(artifact: sub, assessor: teacher, user: student, assessment: { assessment_type: "grading", criterion_c1: { points: 5, comments: "Nice" } })

puts({
  root_id: root.id,
  course_id: course.id,
  rubric_id: rubric.id,
  student_id: student.id,
  teacher_p:,
  student_p:,
  outsider_p:
}.to_json)
