# frozen_string_literal: true
# Seeds deterministic fixtures for `speedgrader` HTTP parity on the current slot DB.
# Prints `SPEEDGRADER_FIXTURES=<json>` on stdout.

require "json"

# Clean slate (same order as test harness)
Account.site_admin
root = Account.default
root.enable_service(:avatars)
root.save!

def mk_user(name, email, root)
  u = User.create!(name:, short_name: name, sortable_name: name.split.reverse.join(", "))
  p = u.pseudonyms.create!(
    unique_id: email,
    account: root,
    password: "password123",
    password_confirmation: "password123"
  )
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p.id]
end

suffix = Time.now.to_i.to_s[-5..]
teacher, teacher_p = mk_user("Prof Ada", "sg_teacher_#{suffix}@example.com", root)
ta1, ta1_p = mk_user("TA One", "sg_ta1_#{suffix}@example.com", root)
ta2, ta2_p = mk_user("TA Two", "sg_ta2_#{suffix}@example.com", root)
ta3, ta3_p = mk_user("TA Three", "sg_ta3_#{suffix}@example.com", root)
admin, admin_p = mk_user("Admin Allow", "sg_admin_#{suffix}@example.com", root)
admin_deny, admin_deny_p = mk_user("Admin Deny", "sg_admin_deny_#{suffix}@example.com", root)
student1, student1_p = mk_user("Alice Student", "sg_s1_#{suffix}@example.com", root)
student2, student2_p = mk_user("Bob Student", "sg_s2_#{suffix}@example.com", root)
student3, student3_p = mk_user("Cara Student", "sg_s3_#{suffix}@example.com", root)
inactive_s, inactive_p = mk_user("Dan Inactive", "sg_s4_#{suffix}@example.com", root)
concluded_s, concluded_p = mk_user("Eve Concluded", "sg_s5_#{suffix}@example.com", root)
outsider, outsider_p = mk_user("Out Sider", "sg_out_#{suffix}@example.com", root)

root.account_users.create!(user: admin)

sub_acct = root.sub_accounts.create!(name: "SG Restricted SubAccount #{suffix}")
admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
sub_acct.role_overrides.create!(role: admin_role, permission: "select_final_grade", enabled: false)
sub_acct.account_users.create!(user: admin_deny, role: admin_role)

def build_course_suite(account:, name:, teacher:, ta1:, ta2:, ta3:, student1:, student2:, student3:, inactive_s:, concluded_s:)
  c = account.courses.create!(name:, course_code: name[0..12], workflow_state: "available")
  sec1 = c.course_sections.create!(name: "Section A")
  sec2 = c.course_sections.create!(name: "Section B")

  c.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(ta1, "TaEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(ta2, "TaEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(ta3, "TaEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(student1, "StudentEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(student2, "StudentEnrollment", enrollment_state: "active", section: sec1)
  c.enroll_user(student3, "StudentEnrollment", enrollment_state: "active", section: sec2)
  e_inact = c.enroll_user(inactive_s, "StudentEnrollment", enrollment_state: "active", section: sec1)
  e_inact.deactivate
  e_conc = c.enroll_user(concluded_s, "StudentEnrollment", enrollment_state: "active", section: sec1)
  e_conc.conclude

  c.create_late_policy!(
    late_submission_deduction_enabled: true,
    late_submission_deduction: 10,
    late_submission_interval: "day",
    missing_submission_deduction_enabled: false
  )

  # 1. Basic assignment + rubric
  basic = c.assignments.create!(
    title: "Basic Essay",
    points_possible: 10,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    due_at: Time.utc(2026, 12, 1, 23, 59, 0)
  )
  basic_s1 = basic.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Hello essay</p>")
  basic_s1.add_comment(author: student1, comment: "Student question")
  basic_s1.add_comment(author: teacher, comment: "Teacher reply")
  basic.grade_student(student1, grader: teacher, score: 9)
  basic.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Second essay</p>")

  rubric = c.rubrics.create!(
    title: "Essay Rubric",
    points_possible: 10,
    data: [
      {
        id: "crit_1",
        points: 10.0,
        description: "Clarity",
        long_description: "Clear writing",
        ratings: [
          { id: "rat_1", points: 10.0, description: "Full Marks", long_description: "Great" },
          { id: "rat_2", points: 5.0, description: "Partial", long_description: "Okay" },
          { id: "rat_3", points: 0.0, description: "No Marks", long_description: "Missing" }
        ]
      }
    ]
  )
  basic_ra = rubric.associate_with(basic, c, purpose: "grading", use_for_grading: false)
  basic_ra.assess(
    assessor: teacher,
    user: student1,
    artifact: basic_s1,
    assessment: {
      assessment_type: "grading",
      criterion_crit_1: { points: 9, comments: "Good job" }
    }
  )

  # 2. Moderated assignment (names visible, comments visible)
  mod_asg = c.assignments.create!(
    title: "Moderated Assignment",
    points_possible: 20,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    moderated_grading: true,
    grader_count: 2,
    final_grader_id: teacher.id,
    grader_names_visible_to_final_grader: true,
    grader_comments_visible_to_graders: true,
    graders_anonymous_to_graders: false
  )
  mod_s1 = mod_asg.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Mod sub 1</p>")
  mod_s2 = mod_asg.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Mod sub 2</p>")
  mod_s1.add_comment(author: student1, comment: "Student note")
  mod_asg.grade_student(student1, grader: ta1, score: 15, provisional: true)
  mod_asg.grade_student(student1, grader: ta2, score: 18, provisional: true)
  mod_s1.add_comment(author: ta1, comment: "TA1 provisional note", provisional: true)
  mod_s1.add_comment(author: ta2, comment: "TA2 provisional note", provisional: true)
  mod_asg.grade_student(student2, grader: ta1, score: 14, provisional: true)
  mod_asg.grade_student(student2, grader: ta2, score: 16, provisional: true)

  mod_pg1 = mod_s1.provisional_grade(ta1)
  mod_pg2 = mod_s1.provisional_grade(ta2)
  mod_pg3 = mod_s2.provisional_grade(ta1)
  mod_pg4 = mod_s2.provisional_grade(ta2)

  mod_rubric = c.rubrics.create!(
    title: "Mod Rubric",
    points_possible: 20,
    data: [
      {
        id: "mcrit_1",
        points: 20.0,
        description: "Depth",
        long_description: "",
        ratings: [
          { id: "mrat_1", points: 20.0, description: "Full", long_description: "" },
          { id: "mrat_2", points: 0.0, description: "None", long_description: "" }
        ]
      }
    ]
  )
  mod_ra = mod_rubric.associate_with(mod_asg, c, purpose: "grading", use_for_grading: true)
  mod_ra.assess(
    assessor: ta1,
    user: student1,
    artifact: mod_pg1,
    assessment: { assessment_type: "grading", criterion_mcrit_1: { points: 15, comments: "TA1 rubric note" } }
  )

  # 3. Anonymous + Moderated (ALL identities hidden!)
  anon_mod = c.assignments.create!(
    title: "Anon Moderated",
    points_possible: 20,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    moderated_grading: true,
    anonymous_grading: true,
    grader_count: 2,
    final_grader_id: teacher.id,
    grader_names_visible_to_final_grader: false,
    grader_comments_visible_to_graders: true,
    graders_anonymous_to_graders: true
  )
  am_s1 = anon_mod.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Anon mod sub 1</p>")
  am_s2 = anon_mod.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Anon mod sub 2</p>")
  am_s1.add_comment(author: student1, comment: "Secret student comment")
  anon_mod.grade_student(student1, grader: ta1, score: 12, provisional: true)
  anon_mod.grade_student(student1, grader: ta2, score: 17, provisional: true)
  am_s1.add_comment(author: ta1, comment: "Anon TA1 comment", provisional: true)
  am_s1.add_comment(author: ta2, comment: "Anon TA2 comment", provisional: true)
  am_pg1 = am_s1.provisional_grade(ta1)
  am_pg2 = am_s1.provisional_grade(ta2)

  # 4. Moderated with hidden grader comments
  hidden_mod = c.assignments.create!(
    title: "Hidden Comments Mod",
    points_possible: 10,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    moderated_grading: true,
    grader_count: 2,
    final_grader_id: teacher.id,
    grader_names_visible_to_final_grader: false,
    grader_comments_visible_to_graders: false,
    graders_anonymous_to_graders: true
  )
  hm_s1 = hidden_mod.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Hidden mod</p>")
  hidden_mod.grade_student(student1, grader: ta1, score: 6, provisional: true)
  hidden_mod.grade_student(student1, grader: ta2, score: 8, provisional: true)
  hm_s1.add_comment(author: ta1, comment: "Secret TA1", provisional: true)
  hm_s1.add_comment(author: ta2, comment: "Secret TA2", provisional: true)

  # 5. Empty moderated assignment (for publish 200 without GradeCalculator)
  empty_mod = c.assignments.create!(
    title: "Empty Moderated",
    points_possible: 10,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    moderated_grading: true,
    grader_count: 2,
    final_grader_id: teacher.id
  )

  # 6. Unpublished assignment
  unpub = c.assignments.create!(
    title: "Draft Assignment",
    points_possible: 10,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "unpublished"
  )

  # 7. Attachment + turnitin_data assignment
  att_asg = c.assignments.create!(
    title: "Upload Essay",
    points_possible: 10,
    grading_type: "points",
    submission_types: "online_upload",
    workflow_state: "published"
  )
  att1 = Attachment.create!(
    context: student1,
    user: student1,
    display_name: "paper.txt",
    filename: "paper.txt",
    content_type: "text/plain",
    size: 45,
    file_state: "available"
  )
  att_s1 = att_asg.submit_homework(student1, submission_type: "online_upload", attachments: [att1])
  att_s1.update_column(:turnitin_data, { "submission_#{att_s1.id}" => { similarity_score: 42, state: "scored" } })

  # 8. Classic quiz assignment
  quiz = c.quizzes.create!(title: "Classic Quiz 1", quiz_type: "assignment", points_possible: 10, workflow_state: "available")
  quiz.publish!
  quiz_asg = quiz.assignment
  qs1 = quiz.quiz_submissions.create!(user: student1, attempt: 1, workflow_state: "complete", score: 8, kept_score: 8, finished_at: Time.utc(2026, 11, 20, 12, 0, 0))
  qs1.submission.update_columns(quiz_submission_id: qs1.id, submission_type: "online_quiz", score: 8, grade: "8", workflow_state: "graded", attempt: 1, submitted_at: Time.utc(2026, 11, 20, 12, 0, 0))
  qs1.with_versioning(explicit: true) { qs1.save! }

  {
    course_id: c.id,
    sec1_id: sec1.id,
    sec2_id: sec2.id,
    basic: { id: basic.id, s1_id: basic_s1.id, ra_id: basic_ra.id, rubric_id: rubric.id },
    att: { id: att_asg.id },
    quiz: { id: quiz_asg.id },
    mod: {
      id: mod_asg.id,
      s1_id: mod_s1.id, s1_updated_at: mod_s1.reload.updated_at.iso8601,
      s1_anon_id: mod_s1.anonymous_id,
      s2_id: mod_s2.id,
      pg1_id: mod_pg1.id, pg2_id: mod_pg2.id, pg3_id: mod_pg3.id, pg4_id: mod_pg4.id,
      ra_id: mod_ra.id
    },
    anon_mod: {
      id: anon_mod.id,
      s1_id: am_s1.id, s1_updated_at: am_s1.reload.updated_at.iso8601,
      s1_anon_id: am_s1.anonymous_id,
      s2_anon_id: am_s2.anonymous_id,
      pg1_id: am_pg1.id, pg2_id: am_pg2.id
    },
    hidden_mod: { id: hidden_mod.id, s1_id: hm_s1.id, s1_updated_at: hm_s1.reload.updated_at.iso8601 },
    empty_mod: { id: empty_mod.id },
    unpub: { id: unpub.id }
  }
end

common_args = {
  teacher:, ta1:, ta2:, ta3:, student1:, student2:, student3:, inactive_s:, concluded_s:
}

read_course = build_course_suite(account: sub_acct, name: "SG Read Course #{suffix}", **common_args)
write_rails = build_course_suite(account: sub_acct, name: "SG Write Rails #{suffix}", **common_args)
write_rust  = build_course_suite(account: sub_acct, name: "SG Write Rust #{suffix}", **common_args)

def build_nolp_suite(account:, name:, teacher:, ta1:, ta2:, student1:)
  c = account.courses.create!(name:, course_code: name[0..12], workflow_state: "available")
  c.enable_feature!(:enhanced_rubrics)
  c.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
  c.enroll_user(ta1, "TaEnrollment", enrollment_state: "active")
  c.enroll_user(ta2, "TaEnrollment", enrollment_state: "active")
  c.enroll_user(student1, "StudentEnrollment", enrollment_state: "active")

  # Enhanced rubrics + outcome HTML test
  lo = c.learning_outcomes.create!(title: "Outcome Alpha", short_description: "Alpha")
  er_asg = c.assignments.create!(title: "ER Outcome Asg", points_possible: 10, grading_type: "points", submission_types: "online_text_entry", workflow_state: "published")
  er_rubric = c.rubrics.create!(
    title: "Outcome Rubric",
    points_possible: 10,
    data: [{ id: "oc_1", points: 10.0, learning_outcome_id: lo.id, description: "Alpha", ratings: [{ id: "or_1", points: 10.0, description: "Full" }] }]
  )
  er_rubric.associate_with(er_asg, c, purpose: "grading", use_for_grading: false)

  # Moderated assignment (no late policy) for Rust provisional_grades#publish + POST _method=put select
  mod_asg = c.assignments.create!(
    title: "NoLP Moderated",
    points_possible: 20,
    grading_type: "points",
    submission_types: "online_text_entry",
    workflow_state: "published",
    moderated_grading: true,
    grader_count: 2,
    final_grader_id: teacher.id
  )
  ms1 = mod_asg.submit_homework(student1, submission_type: "online_text_entry", body: "<p>NoLP sub</p>")
  mod_asg.grade_student(student1, grader: ta1, score: 15, provisional: true)
  mod_asg.grade_student(student1, grader: ta2, score: 18, provisional: true)
  ms1.add_comment(author: ta2, comment: "TA2 chosen comment", provisional: true)
  pg1 = ms1.provisional_grade(ta1)
  pg2 = ms1.provisional_grade(ta2)

  # Non-moderated assignment with use_for_grading rubric (no late policy)
  ufg_asg = c.assignments.create!(title: "UFG Rubric Asg", points_possible: 10, grading_type: "points", submission_types: "online_text_entry", workflow_state: "published")
  ufg_s1 = ufg_asg.submit_homework(student1, submission_type: "online_text_entry", body: "<p>UFG sub</p>")
  ufg_rubric = c.rubrics.create!(
    title: "UFG Rubric",
    points_possible: 10,
    data: [{ id: "uc_1", points: 10.0, description: "Quality", ratings: [{ id: "ur_1", points: 10.0, description: "Great" }, { id: "ur_2", points: 5.0, description: "Ok" }] }]
  )
  ufg_ra = ufg_rubric.associate_with(ufg_asg, c, purpose: "grading", use_for_grading: true)

  {
    course_id: c.id,
    er_asg_id: er_asg.id,
    mod_id: mod_asg.id,
    pg1_id: pg1.id,
    pg2_id: pg2.id,
    ufg_asg_id: ufg_asg.id,
    ufg_s1_id: ufg_s1.id,
    ufg_ra_id: ufg_ra.id,
    ufg_rubric_id: ufg_rubric.id,
  }
end

nolp_rails = build_nolp_suite(account: sub_acct, name: "SG NoLP Rails #{suffix}", teacher:, ta1:, ta2:, student1:)
nolp_rust  = build_nolp_suite(account: sub_acct, name: "SG NoLP Rust #{suffix}", teacher:, ta1:, ta2:, student1:)

out = {
  users: {
    teacher: { id: teacher.id, pseudonym: teacher_p, name: teacher.name },
    ta1: { id: ta1.id, pseudonym: ta1_p, name: ta1.name },
    ta2: { id: ta2.id, pseudonym: ta2_p, name: ta2.name },
    ta3: { id: ta3.id, pseudonym: ta3_p, name: ta3.name },
    admin: { id: admin.id, pseudonym: admin_p, name: admin.name },
    admin_deny: { id: admin_deny.id, pseudonym: admin_deny_p, name: admin_deny.name },
    student1: { id: student1.id, pseudonym: student1_p, name: student1.name },
    student2: { id: student2.id, pseudonym: student2_p, name: student2.name },
    student3: { id: student3.id, pseudonym: student3_p, name: student3.name },
    inactive_s: { id: inactive_s.id, pseudonym: inactive_p },
    concluded_s: { id: concluded_s.id, pseudonym: concluded_p },
    outsider: { id: outsider.id, pseudonym: outsider_p }
  },
  read: read_course,
  write_rails:,
  write_rust:,
  nolp_rails:,
  nolp_rust:
}

puts "SPEEDGRADER_FIXTURES=#{JSON.generate(out)}"
