# Runs under `rails runner` (test env) for http_diff_grade_summary_rubrics.py.
# Sets up a course with rubric-assessed assignments (graded/posted, unposted/muted,
# hide_points, non-grading rubric, peer review, unread rubric dot) and
# teacher/student/observer/outsider users.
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
observer, observer_p = mk_user("observer")
outsider, outsider_p = mk_user("outsider")

course = Course.create!(name: "Rubric Grades", course_code: "RG1", account: root, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
obs_e = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
obs_e.update!(associated_user_id: student.id)

a1 = course.assignments.create!(title: "Posted Rubric Asgn", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
r1 = Rubric.create!(context: course, title: "Main Rubric", points_possible: 10)
r1.update!(data: [
  { id: "c1", description: "Quality", long_description: "Details", points: 10.0,
    ratings: [
      { id: "r_hi", description: "Great", long_description: "", points: 10.0 },
      { id: "r_lo", description: "Needs work", long_description: "", points: 0.0 }
    ] }
])
ra1 = RubricAssociation.create!(context: course, rubric: r1, association_object: a1, purpose: :grading, use_for_grading: true)
sub1 = a1.submit_homework(student, body: "my essay", submission_type: "online_text_entry")
ra1.assess(user: student, assessor: teacher, artifact: sub1, assessment: {
  assessment_type: "grading",
  criterion_c1: { points: 10, comments: "Nice job!" }
})

a2 = course.assignments.create!(title: "Hidden Points Rubric", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry")
r2 = Rubric.create!(context: course, title: "Feedback Rubric", points_possible: 5)
r2.update!(data: [
  { id: "c2", description: "Clarity", long_description: "", points: 5.0,
    ratings: [{ id: "r2_1", description: "Clear", long_description: "", points: 5.0 }] }
])
ra2 = RubricAssociation.create!(context: course, rubric: r2, association_object: a2, purpose: :grading, use_for_grading: false, hide_points: true, hide_score_total: true)
sub2 = a2.submit_homework(student, body: "second essay", submission_type: "online_text_entry")
ra2.assess(user: student, assessor: teacher, artifact: sub2, assessment: {
  assessment_type: "grading",
  criterion_c2: { points: 5, comments: "Very clear" }
})

# Muted/unposted assignment with a rubric assessment (student must NOT see teacher's assessment!)
a3 = course.assignments.create!(title: "Unposted Rubric", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
a3.ensure_post_policy(post_manually: true)
ra3 = RubricAssociation.create!(context: course, rubric: r1, association_object: a3, purpose: :grading, use_for_grading: true)
sub3 = a3.submit_homework(student, body: "draft", submission_type: "online_text_entry")
ra3.assess(user: student, assessor: teacher, artifact: sub3, assessment: {
  assessment_type: "grading",
  criterion_c1: { points: 8, comments: "Hidden until posted" }
})

puts({
  root_id: root.id,
  teacher_p:,
  student_p:,
  observer_p:,
  outsider_p:,
  course_id: course.id,
  student_id: student.id
}.to_json)
