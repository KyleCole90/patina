# frozen_string_literal: true
# Twin worlds for Batch 4: rubrics upload/template/by_import_id, question_banks reorder, root assessment_questions, account_default write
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
Account.site_admin.enable_feature!(:default_account_grading_scheme)
sides = %w[a b].to_h do |side|
  acct = root.sub_accounts.create!(name: "Sub #{side}")
  course = Course.create!(name: "Course #{side}", course_code: "C#{side}", account: acct, workflow_state: "available")
  t1 = User.create!(name: "teacher1 #{side}", short_name: "teacher1 #{side}", workflow_state: "registered")
  t1p = t1.pseudonyms.create!(unique_id: "teacher1#{side}@example.com", account: root)
  course.enroll_teacher(t1, enrollment_state: "active")
  s1 = User.create!(name: "student1 #{side}", short_name: "student1 #{side}", workflow_state: "registered")
  s1p = s1.pseudonyms.create!(unique_id: "student1#{side}@example.com", account: root)
  course.enroll_student(s1, enrollment_state: "active")
  admin = User.create!(name: "admin #{side}", short_name: "admin #{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  root.account_users.create!(user: admin)

  # Rubric imports + imported rubrics
  c_imp = RubricImport.create!(root_account: root, course: course, user: t1, progress: 100, workflow_state: "succeeded", error_count: 0, error_data: [])
  a_imp = RubricImport.create!(root_account: root, account: acct, user: admin, progress: 100, workflow_state: "succeeded", error_count: 0, error_data: [])
  r_c = Rubric.new(context: course, title: "ImpC #{side}", user: t1, rubric_imports_id: c_imp.id)
  r_c.data = [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }] }]
  r_c.points_possible = 5
  r_c.save!
  r_a = Rubric.new(context: acct, title: "ImpA #{side}", user: admin, rubric_imports_id: a_imp.id)
  r_a.data = [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }] }]
  r_a.points_possible = 5
  r_a.save!

  # Question banks + assessment questions for reorder
  cb = course.assessment_question_banks.create!(title: "CB #{side}")
  cq1 = cb.assessment_questions.create!(question_data: { name: "Q1", question_type: "essay_question", question_text: "q1" })
  cq2 = cb.assessment_questions.create!(question_data: { name: "Q2", question_type: "essay_question", question_text: "q2" })
  cq3 = cb.assessment_questions.create!(question_data: { name: "Q3", question_type: "essay_question", question_text: "q3" })
  ab = acct.assessment_question_banks.create!(title: "AB #{side}")
  aq1 = ab.assessment_questions.create!(question_data: { name: "AQ1", question_type: "essay_question", question_text: "aq1" })
  aq2 = ab.assessment_questions.create!(question_data: { name: "AQ2", question_type: "essay_question", question_text: "aq2" })

  # Grading standard + letter_grade assignment + graded submission for account_default recompute
  gs = acct.grading_standards.create!(
    title: "GS #{side}",
    data: [["A", 0.9], ["B", 0.7], ["F", 0.0]],
    user: admin,
    scaling_factor: 1.0
  )
  asg = course.assignments.create!(title: "LG #{side}", points_possible: 100, grading_type: "letter_grade", workflow_state: "published")
  sub = asg.find_or_create_submission(s1)
  asg.grade_student(s1, score: 75, grader: t1)

  [side, {
    acct: acct.id, course: course.id,
    t1: t1.id, t1p: t1p.id, s1: s1.id, s1p: s1p.id, admin: admin.id, ap: ap.id,
    c_imp: c_imp.id, a_imp: a_imp.id,
    cb: cb.id, cq1: cq1.id, cq2: cq2.id, cq3: cq3.id,
    ab: ab.id, aq1: aq1.id, aq2: aq2.id,
    gs: gs.id, asg: asg.id, sub: sub.id,
  }]
end
puts({ sides: }.to_json)
