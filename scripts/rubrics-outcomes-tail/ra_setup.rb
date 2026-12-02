# frozen_string_literal: true
# Twin worlds for rubric_assessments (create, update, destroy, remind, export)
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
root = Account.default
Notification.find_or_create_by!(name: "Rubric Assessment Submission Reminder") do |n|
  n.category = "Grading"
  n.subject = "Reminder to Assess"
end
outcome = root.created_learning_outcomes.create!(
  short_description: "O1",
  rubric_criterion: { mastery_points: 3, ratings: [{ description: "Good", points: 5 }, { description: "Bad", points: 0 }] }
)
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", course_code: "C#{side}", account: root, workflow_state: "available")
  t1 = User.create!(name: "teacher1 #{side}", short_name: "teacher1 #{side}", sortable_name: "teacher1, #{side}", workflow_state: "registered")
  t1p = t1.pseudonyms.create!(unique_id: "teacher1#{side}@example.com", account: root)
  course.enroll_teacher(t1, enrollment_state: "active")
  t2 = User.create!(name: "teacher2 #{side}", short_name: "teacher2 #{side}", sortable_name: "teacher2, #{side}", workflow_state: "registered")
  t2p = t2.pseudonyms.create!(unique_id: "teacher2#{side}@example.com", account: root)
  course.enroll_teacher(t2, enrollment_state: "active")
  s1 = User.create!(name: "student1 #{side}", short_name: "student1 #{side}", sortable_name: "Alpha, Student #{side}", workflow_state: "registered")
  s1p = s1.pseudonyms.create!(unique_id: "student1#{side}@example.com", account: root)
  course.enroll_student(s1, enrollment_state: "active")
  s2 = User.create!(name: "student2 #{side}", short_name: "student2 #{side}", sortable_name: "Beta, Student #{side}", workflow_state: "registered")
  s2p = s2.pseudonyms.create!(unique_id: "student2#{side}@example.com", account: root)
  course.enroll_student(s2, enrollment_state: "active")
  s2.communication_channels.create!(path: "student2#{side}@example.com", path_type: "email", workflow_state: "active")
  s3 = User.create!(name: "student3 #{side}", short_name: "student3 #{side}", sortable_name: "Gamma, Student #{side}", workflow_state: "registered")
  s3p = s3.pseudonyms.create!(unique_id: "student3#{side}@example.com", account: root)
  course.enroll_student(s3, enrollment_state: "active")
  admin = User.create!(name: "admin #{side}", short_name: "admin #{side}", sortable_name: "admin, #{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  root.account_users.create!(user: admin)

  r1 = Rubric.new(context: course, title: "R1 #{side}", user: t1)
  r1.data = [
    { id: "c1", description: "Crit One", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] },
    { id: "c2", description: "Outcome Crit", points: 5, learning_outcome_id: outcome.id, mastery_points: 3, ratings: [{ id: "r3", description: "Good", points: 5 }, { id: "r4", description: "Bad", points: 0 }] }
  ]
  r1.points_possible = 10
  r1.save!

  a1 = course.assignments.create!(title: "A1 #{side}", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
  g1 = r1.associate_with(a1, course, purpose: "grading", use_for_grading: true)
  sub1 = a1.find_or_create_submission(s1)
  sub2 = a1.find_or_create_submission(s2)
  sub3 = a1.find_or_create_submission(s3)
  ar1 = g1.assessment_requests.create!(user: s1, asset: sub1, assessor: s2, assessor_asset: sub2)

  # Pre-existing assessment for destroy tests (separate assignment so grading score stays clean)
  a_del = course.assignments.create!(title: "ADel #{side}", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
  g_del = r1.associate_with(a_del, course, purpose: "grading", use_for_grading: false)
  sub_d1 = a_del.find_or_create_submission(s1)
  sub_d2 = a_del.find_or_create_submission(s2)
  ra_del1 = g_del.assess(assessor: t1, user: s1, artifact: sub_d1, assessment: { assessment_type: "grading", criterion_c1: { points: 5, comments: "ok" }, criterion_c2: { points: 5, comments: "great" } })
  ra_del2 = g_del.assess(assessor: t1, user: s2, artifact: sub_d2, assessment: { assessment_type: "grading", criterion_c1: { points: 5 } })
  ra_del3 = g_del.assess(assessor: t2, user: s1, artifact: sub_d1, assessment: { assessment_type: "peer_review", criterion_c1: { points: 5 } })

  # Anonymous assignment for export error check, and no-rubric assignment
  a_anon = course.assignments.create!(title: "AAnon #{side}", points_possible: 10, workflow_state: "published", anonymous_grading: true, moderated_grading: true, grader_count: 1)
  r1.associate_with(a_anon, course, purpose: "grading", use_for_grading: false)
  a_norub = course.assignments.create!(title: "ANoRub #{side}", points_possible: 10, workflow_state: "published")

  # Account & User rubric associations + assessments
  acct = root.sub_accounts.create!(name: "Sub #{side}")
  r_acct = Rubric.new(context: acct, title: "RAcct #{side}", user: admin)
  r_acct.data = [{ id: "ca1", description: "AC", points: 5, ratings: [{ id: "ra1", description: "Full", points: 5 }] }]
  r_acct.points_possible = 5
  r_acct.save!
  b_acct = r_acct.associate_with(a_del, acct, purpose: "bookmark")
  ra_acct = RubricAssessment.create!(user: s1, rubric: r_acct, rubric_association: b_acct, artifact: sub_d1, assessment_type: "grading", assessor: admin, score: 5)

  b_user = r1.associate_with(a_del, course, purpose: "bookmark")
  b_user.update_columns(context_type: "User", context_id: t1.id)
  ra_user = RubricAssessment.create!(user: s1, rubric: r1, rubric_association: b_user, artifact: sub_d1, assessment_type: "grading", assessor: t1, score: 5)

  [side, {
    root: root.id, course: course.id, acct: acct.id,
    t1: t1.id, t1p: t1p.id, t2: t2.id, t2p: t2p.id,
    s1: s1.id, s1p: s1p.id, s2: s2.id, s2p: s2p.id, s3: s3.id, s3p: s3p.id,
    admin: admin.id, ap: ap.id,
    r1: r1.id, r_acct: r_acct.id,
    a1: a1.id, g1: g1.id, ar1: ar1.id,
    sub1: sub1.id, sub2: sub2.id, sub3: sub3.id,
    a_del: a_del.id, g_del: g_del.id,
    sub_d1: sub_d1.id, sub_d2: sub_d2.id,
    ra_del1: ra_del1.id, ra_del2: ra_del2.id, ra_del3: ra_del3.id,
    a_anon: a_anon.id, a_norub: a_norub.id,
    b_acct: b_acct.id, ra_acct: ra_acct.id,
    b_user: b_user.id, ra_user: ra_user.id,
  }]
end
puts({ sides: }.to_json)
