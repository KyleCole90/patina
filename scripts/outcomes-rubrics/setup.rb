# frozen_string_literal: true
# Seeds a rich outcomes-rubrics test world on the current slot DB and prints JSON
# with tokens and IDs for rust/scripts/outcomes-rubrics/http_diff.py.

require "json"

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.enable_feature!(:account_level_mastery_scales)
root.enable_feature!(:improved_outcomes_management)
root.enable_feature!(:enhanced_rubrics)
root.save!

sub_acct = root.sub_accounts.create!(name: "Outcomes Sub Account")

def make_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.preferences = {}
  u.save!
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "outcomes_rubrics_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token, p.id]
end

site_admin_user, site_admin_tok, site_admin_pid = make_user(root, "OR Site Admin", "or_siteadmin@example.com")
Account.site_admin.account_users.create!(user: site_admin_user)

admin, admin_tok, admin_pid = make_user(root, "OR Admin", "or_admin@example.com")
root.account_users.create!(user: admin)

teacher, teacher_tok, teacher_pid = make_user(root, "OR Teacher", "or_teacher@example.com")
student1, student1_tok, student1_pid = make_user(root, "OR Student One", "or_student1@example.com")
student2, student2_tok, student2_pid = make_user(root, "OR Student Two", "or_student2@example.com")
outsider, outsider_tok, outsider_pid = make_user(root, "OR Outsider", "or_outsider@example.com")

c1 = Course.create!(name: "Outcomes 101", account: sub_acct, workflow_state: "available")
c1.enable_feature!(:enhanced_rubrics)
sec1 = c1.course_sections.create!(name: "Section A")
sec2 = c1.course_sections.create!(name: "Section B")
c1.enroll_teacher(teacher, enrollment_state: "active", section: sec1)
c1.enroll_student(student1, enrollment_state: "active", section: sec1)
c1.enroll_student(student2, enrollment_state: "active", section: sec2)

c2 = Course.create!(name: "Unpublished Outcomes", account: root, workflow_state: "created")
c2.enroll_teacher(teacher, enrollment_state: "active")

# Legacy rubrics course (enhanced_rubrics disabled) for legacy rubrics#index/show HTML parity
c_legacy = Course.create!(name: "Legacy Rubrics 101", account: root, workflow_state: "available")
c_legacy.disable_feature!(:enhanced_rubrics)
c_legacy.enroll_teacher(teacher, enrollment_state: "active")
c_legacy.enroll_student(student1, enrollment_state: "active")
r_legacy = c_legacy.rubrics.create!(
  title: "Legacy Rubric One",
  points_possible: 10.0,
  data: [
    {
      id: "lcrit_1",
      description: "Clarity",
      long_description: "Clear writing",
      points: 10.0,
      mastery_points: 7.0,
      ratings: [
        { id: "lrat_1", description: "Excellent", long_description: "Very clear", points: 10.0 },
        { id: "lrat_2", description: "Needs Work", long_description: "", points: 0.0 }
      ]
    }
  ]
)
c_legacy.rubric_associations.create!(rubric: r_legacy, association_object: c_legacy, purpose: "bookmark", bookmarked: true)

# Root outcome groups
global_root = LearningOutcomeGroup.global_root_outcome_group
acct_root = root.root_outcome_group
sub_acct_root = sub_acct.root_outcome_group
course_root = c1.root_outcome_group

acct_sub = root.learning_outcome_groups.create!(
  title: "Account Subgroup",
  description: "Account level group",
  learning_outcome_group: acct_root
)
course_sub = c1.learning_outcome_groups.create!(
  title: "Course Subgroup",
  description: "Course level group",
  learning_outcome_group: course_root
)

# Outcomes
o_acct = root.created_learning_outcomes.create!(
  title: "Critical Thinking",
  short_description: "Critical Thinking",
  description: "Analyze arguments carefully",
  display_name: "CT-1",
  calculation_method: "decaying_average",
  calculation_int: 65,
  data: {
    rubric_criterion: {
      mastery_points: 3.0,
      points_possible: 4.0,
      ratings: [
        { description: "Exceeds Mastery", points: 4.0 },
        { description: "Mastery", points: 3.0 },
        { description: "Near Mastery", points: 2.0 },
        { description: "Below Mastery", points: 1.0 }
      ]
    }
  }
)
acct_sub.add_outcome(o_acct)
course_root.add_outcome(o_acct)

o_course1 = c1.created_learning_outcomes.create!(
  title: "Lab Technique",
  short_description: "Lab Technique",
  description: "Follow lab safety procedures",
  display_name: "LT-1",
  calculation_method: "highest",
  data: {
    rubric_criterion: {
      mastery_points: 3.0,
      points_possible: 5.0,
      ratings: [
        { description: "Exemplary", points: 5.0 },
        { description: "Proficient", points: 3.0 },
        { description: "Developing", points: 1.0 }
      ]
    }
  }
)
course_sub.add_outcome(o_course1)

o_course2 = c1.created_learning_outcomes.create!(
  title: "Written Report",
  short_description: "Written Report",
  description: "Write clear summaries",
  calculation_method: "latest",
  data: {
    rubric_criterion: {
      mastery_points: 3.0,
      points_possible: 4.0,
      ratings: [
        { description: "Mastery", points: 4.0 },
        { description: "Pass", points: 3.0 },
        { description: "Fail", points: 0.0 }
      ]
    }
  }
)
course_root.add_outcome(o_course2)

# Outcome proficiency on root account
prof = OutcomeProficiency.new(context: root, root_account: root)
prof.outcome_proficiency_ratings.build(description: "Exceeds", points: 4.0, mastery: false, color: "00AC18", root_account: root)
prof.outcome_proficiency_ratings.build(description: "Meets", points: 3.0, mastery: true, color: "4AA02C", root_account: root)
prof.outcome_proficiency_ratings.build(description: "Near", points: 2.0, mastery: false, color: "FFC100", root_account: root)
prof.outcome_proficiency_ratings.build(description: "Below", points: 1.0, mastery: false, color: "EE0612", root_account: root)
prof.save!

# Assignment, Rubric, Association, Assessments, Outcome Results
a1 = c1.assignments.create!(
  title: "Essay 1",
  points_possible: 10.0,
  workflow_state: "published",
  submission_types: "online_text_entry"
)

rubric1 = c1.rubrics.create!(
  title: "Essay Rubric",
  description: "Grades Essay 1",
  points_possible: 9.0,
  data: [
    {
      id: "crit_1",
      description: "Critical Thinking",
      long_description: "Analyze arguments",
      points: 4.0,
      mastery_points: 3.0,
      learning_outcome_id: o_acct.id,
      ratings: [
        { id: "r1", description: "Exceeds Mastery", long_description: "", points: 4.0 },
        { id: "r2", description: "Mastery", long_description: "", points: 3.0 },
        { id: "r3", description: "Below", long_description: "", points: 1.0 }
      ]
    },
    {
      id: "crit_2",
      description: "Lab Technique",
      long_description: "Lab safety",
      points: 5.0,
      mastery_points: 3.0,
      learning_outcome_id: o_course1.id,
      ratings: [
        { id: "r4", description: "Exemplary", long_description: "", points: 5.0 },
        { id: "r5", description: "Proficient", long_description: "", points: 3.0 },
        { id: "r6", description: "Developing", long_description: "", points: 1.0 }
      ]
    }
  ]
)
ra_bookmark = RubricAssociation.create!(
  rubric: rubric1,
  context: c1,
  association_object: c1,
  purpose: "bookmark",
  bookmarked: true,
  title: c1.name
)
ra_assign = RubricAssociation.create!(
  rubric: rubric1,
  context: c1,
  association_object: a1,
  purpose: "grading",
  use_for_grading: true,
  title: a1.title
)

rubric_acct = root.rubrics.create!(
  title: "Account Rubric",
  description: "Shared rubric",
  points_possible: 5.0,
  data: [
    {
      id: "acrit_1",
      description: "Clarity",
      long_description: "",
      points: 5.0,
      ratings: [
        { id: "ar1", description: "Full", long_description: "", points: 5.0 },
        { id: "ar2", description: "None", long_description: "", points: 0.0 }
      ]
    }
  ]
)
RubricAssociation.create!(
  rubric: rubric_acct,
  context: root,
  association_object: root,
  purpose: "bookmark",
  bookmarked: true,
  title: root.name
)

# Submissions & Rubric Assessments & Outcome Results
sub1 = a1.submissions.find_by!(user_id: student1.id)
sub1.update!(grader: teacher, submitted_at: now - 2.days, graded_at: now - 1.day, score: 8.0, grade: "8", workflow_state: "graded")

sub2 = a1.submissions.find_by!(user_id: student2.id)
sub2.update!(grader: teacher, submitted_at: now - 2.days, graded_at: now - 1.day, score: 9.0, grade: "9", workflow_state: "graded")

rass1 = ra_assign.rubric_assessments.create!(
  rubric: rubric1,
  user: student1,
  assessor: teacher,
  artifact: sub1,
  assessment_type: "grading",
  score: 6.0,
  data: [
    { criterion_id: "crit_1", points: 4.0, comments: "Great thinking" },
    { criterion_id: "crit_2", points: 2.0, comments: "Needs care" }
  ]
)

al1 = o_acct.align(a1, c1)
al2 = o_course1.align(a1, c1)

LearningOutcomeResult.create!(
  context: c1,
  user: student1,
  alignment: al1,
  learning_outcome: o_acct,
  associated_asset: a1,
  artifact: sub1,
  score: 4.0,
  possible: 4.0,
  mastery: true,
  percent: 1.0,
  attempt: 1,
  submitted_at: now - 2.days,
  assessed_at: now - 1.day,
  title: "#{student1.name}, #{a1.title}"
)
LearningOutcomeResult.create!(
  context: c1,
  user: student1,
  alignment: al2,
  learning_outcome: o_course1,
  associated_asset: a1,
  artifact: sub1,
  score: 2.0,
  possible: 5.0,
  mastery: false,
  percent: 0.4,
  attempt: 1,
  submitted_at: now - 2.days,
  assessed_at: now - 1.day,
  title: "#{student1.name}, #{a1.title}"
)
LearningOutcomeResult.create!(
  context: c1,
  user: student2,
  alignment: al1,
  learning_outcome: o_acct,
  associated_asset: a1,
  artifact: sub2,
  score: 3.0,
  possible: 4.0,
  mastery: true,
  percent: 0.75,
  attempt: 1,
  submitted_at: now - 2.days,
  assessed_at: now - 1.day,
  title: "#{student2.name}, #{a1.title}"
)
LearningOutcomeResult.create!(
  context: c1,
  user: student2,
  alignment: al2,
  learning_outcome: o_course1,
  associated_asset: a1,
  artifact: sub2,
  score: 5.0,
  possible: 5.0,
  mastery: true,
  percent: 1.0,
  attempt: 1,
  submitted_at: now - 2.days,
  assessed_at: now - 1.day,
  title: "#{student2.name}, #{a1.title}"
)

# Outcome imports (succeeded + failed)
oi_ok = OutcomeImport.create!(
  context: root,
  user: admin,
  workflow_state: "succeeded",
  progress: 100,
  ended_at: now - 1.hour,
  data: { "import_type" => "instructure_csv" }
)
acct_sub.update!(outcome_import_id: oi_ok.id)
root.update!(latest_outcome_import_id: oi_ok.id)

oi_fail = OutcomeImport.create!(
  context: root,
  user: admin,
  workflow_state: "failed",
  progress: 100,
  ended_at: now - 30.minutes,
  data: { "import_type" => "instructure_csv" }
)
OutcomeImportError.create!(outcome_import: oi_fail, row: 2, message: "Bad row format")

# Live assessments
la1 = LiveAssessments::Assessment.create!(context: c1, key: "quiz_1", title: "Live Check 1")
LiveAssessments::Result.create!(
  assessment: la1,
  user: student1,
  assessor: teacher,
  passed: true,
  assessed_at: now - 1.hour
)

# LMGB settings preference for teacher
teacher.set_preference(:learning_mastery_gradebook_settings, c1.id, {
  "show_unassessed_outcomes" => true,
  "show_students_with_no_results" => true,
  "score_display" => "icon_and_points"
})
teacher.save!

puts JSON.pretty_generate(
  now: now.iso8601(6),
  root_id: root.id,
  sub_acct_id: sub_acct.id,
  c1_id: c1.id,
  c2_id: c2.id,
  c_legacy_id: c_legacy.id,
  r_legacy_id: r_legacy.id,
  sec1_id: sec1.id,
  sec2_id: sec2.id,
  site_admin: site_admin_tok,
  admin: admin_tok,
  teacher: teacher_tok,
  student1: student1_tok,
  student2: student2_tok,
  outsider: outsider_tok,
  teacher_id: teacher.id,
  student1_id: student1.id,
  student2_id: student2.id,
  admin_pid: admin_pid,
  teacher_pid: teacher_pid,
  student1_pid: student1_pid,
  outsider_pid: outsider_pid,
  global_root_id: global_root.id,
  acct_root_id: acct_root.id,
  sub_acct_root_id: sub_acct_root.id,
  course_root_id: course_root.id,
  acct_sub_id: acct_sub.id,
  course_sub_id: course_sub.id,
  o_acct_id: o_acct.id,
  o_course1_id: o_course1.id,
  o_course2_id: o_course2.id,
  a1_id: a1.id,
  rubric1_id: rubric1.id,
  rubric_acct_id: rubric_acct.id,
  ra_bookmark_id: ra_bookmark.id,
  ra_assign_id: ra_assign.id,
  rass1_id: rass1.id,
  oi_ok_id: oi_ok.id,
  oi_fail_id: oi_fail.id,
  la1_id: la1.id
)
