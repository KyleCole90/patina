# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w22-grading outcomes/rubrics cases.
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
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
sub = root.sub_accounts.create!(name: "Sub One")
sub2 = sub.sub_accounts.create!(name: "Sub Two")

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
fr, fr_p = make_user(root, "French Teacher")
fr.update!(locale: "fr")
limited, limited_p = make_user(root, "Limited Admin")
role = root.roles.create!(name: "No Outcomes", base_role_type: "AccountMembership")
RoleOverride.create!(context: root, role:, permission: "manage_outcomes", enabled: false)
root.account_users.create!(user: limited, role:)

course = sub2.courses.create!(name: "Course One", workflow_state: "available", root_account: root)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_teacher(fr, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course2 = root.courses.create!(name: "Course Two", workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")

outcome = course.created_learning_outcomes.create!(title: "O1", short_description: "O1")
course.root_outcome_group.add_outcome(outcome)
asg = course.assignments.create!(title: "A1", points_possible: 10, workflow_state: "published")
s_sub = asg.find_or_create_submission(student)

rubric = Rubric.create!(context: course, title: "Course Rubric", data: [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] }], points_possible: 5)
rubric.associate_with(course, course, purpose: "bookmark")
acct_rubric = Rubric.create!(context: root, title: "Account Rubric", data: [{ id: "c1", description: "Crit", points: 3, ratings: [{ id: "r1", description: "Full", points: 3 }] }], points_possible: 3)
acct_rubric.associate_with(root, root, purpose: "bookmark")
user_rubric = Rubric.create!(context: course2, title: "User Rubric", data: [{ id: "c1", description: "Crit", points: 2, ratings: [{ id: "r1", description: "Full", points: 2 }] }], points_possible: 2)
ua = user_rubric.associate_with(course2, course2, purpose: "bookmark")
RubricAssociation.where(id: ua.id).update_all(context_type: "User", context_id: teacher.id)

ra = RubricAssessment.new(rubric:, rubric_association: nil, user: student, assessor: teacher, artifact: s_sub, assessment_type: "grading", score: 1, data: [])
ra.save!(validate: false)
RubricAssessment.where(id: ra.id).update_all(artifact_type: "Assignment", artifact_id: asg.id)
ra_sub = RubricAssessment.new(rubric:, rubric_association: nil, user: student, assessor: teacher, artifact: s_sub, assessment_type: "grading", score: 1, data: [])
ra_sub.save!(validate: false)

lors = {}
align_tag = outcome.align(asg, course)
{
  "nil" => [nil, nil],
  "sub" => ["Submission", s_sub.id],
  "gone" => ["Submission", 999_999],
  "ra_sub" => ["RubricAssessment", ra_sub.id],
  "ra_other" => ["RubricAssessment", ra.id],
  "ra_gone" => ["RubricAssessment", 999_998],
  "other" => ["Course", course.id],
  "qs_noasset" => ["Quizzes::QuizSubmission", 5],
}.each_with_index do |(k, (t, i)), n|
  u = User.create!(name: "LOR #{k}")
  lor = LearningOutcomeResult.new(user: u, learning_outcome: outcome, context: course, alignment: align_tag,
                                  association_type: "Assignment", association_id: asg.id, workflow_state: "active", root_account_id: root.id, score: n)
  lor.save!(validate: false)
  LearningOutcomeResult.where(id: lor.id).update_all(artifact_type: t, artifact_id: i)
  lors[k] = lor.id
end
nctx = LearningOutcomeResult.new(user: User.create!(name: "LOR nctx"), learning_outcome: outcome, context: course, alignment: align_tag,
                                 association_type: "Assignment", association_id: asg.id, workflow_state: "active", root_account_id: root.id)
nctx.save!(validate: false)
LearningOutcomeResult.where(id: nctx.id).update_all(context_id: nil, context_type: nil, context_code: nil)
lors["nctx"] = nctx.id

root.enable_feature!(:restrict_quantitative_data)
rqd = sub2.courses.create!(name: "RQD Course", workflow_state: "available", root_account: root)
rqd.restrict_quantitative_data = true
rqd.save!
rqd.enroll_teacher(teacher, enrollment_state: "active")
rqd.enroll_student(student, enrollment_state: "active")
rqd_asg = rqd.assignments.create!(title: "RQD asg", points_possible: 5)
rqd_rubric = Rubric.create!(context: rqd, title: "RQD Rubric", data: [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }] }], points_possible: 5)
rqd_rubric.associate_with(rqd, rqd, purpose: "bookmark")
rqd_ra = rqd_rubric.associate_with(rqd_asg, rqd, purpose: "grading")
rqd_ra.assess(user: student, assessor: teacher, artifact: rqd_asg.find_or_create_submission(student),
              assessment: { assessment_type: "grading", criterion_c1: { points: 5 } })

mod_asg = course.assignments.create!(title: "Moderated", points_possible: 4, moderated_grading: true, grader_count: 1, final_grader: teacher)
anon_asg = course.assignments.create!(title: "Anonymous", points_possible: 4, anonymous_grading: true)
aud_rubric = Rubric.create!(context: course, title: "Audited Rubric", data: [{ id: "c1", description: "Crit", points: 4, ratings: [{ id: "r1", description: "Full", points: 4 }] }], points_possible: 4)
aud_rubric.associate_with(course, course, purpose: "bookmark")
aud_rubric.associate_with(anon_asg, course, purpose: "grading", use_for_grading: true)

la = LiveAssessments::Assessment.create!(context: course, key: "la1", title: "LA")
ghost = LearningOutcome.create!(short_description: "ghost owner", context: course2)
LearningOutcome.where(id: ghost.id).update_all(context_type: "Account", context_id: 999_997)
course.root_outcome_group.add_outcome(ghost)

root.enable_feature!(:account_level_mastery_scales) if ENV["W23_RUBRICS"]
if ENV["W23_RUBRICS"]
  ["quiz", "quiz_nil", "quiz_old"].each_with_index do |key, index|
    q = course.quizzes.create!(title: "Outcome #{key}", quiz_type: "practice_quiz", workflow_state: "available")
    qs = q.quiz_submissions.create!(user: student, attempt: 1, workflow_state: "complete", score: 8, kept_score: 8,
                                    finished_at: Time.utc(2026, 4, 2, 12))
    lor = LearningOutcomeResult.new(user: student, learning_outcome: outcome, context: course, alignment: align_tag,
                                    association_type: "Assignment", association_id: asg.id, workflow_state: "active", root_account_id: root.id)
    lor.save!(validate: false)
    LearningOutcomeResult.where(id: lor.id).update_all(artifact_type: "Quizzes::QuizSubmission", artifact_id: qs.id,
                                                        associated_asset_type: "Quizzes::Quiz", associated_asset_id: q.id,
                                                        attempt: [1, nil, 0][index])
    lors[key] = lor.id
  end
end

if ENV["W23_CALLBACKS"]
  site_admin.account_users.create!(user: admin)
  PluginSetting.create!(name: "academic_benchmark_importer", settings: { partner_key: "unused", partner_id: "unused" })
  migration = ContentMigration.create!(context: course, user: admin, migration_type: "common_cartridge_importer", workflow_state: "imported")
  migration.migration_issues.create!(issue_type: "warning", workflow_state: "active", description: "Import warning")
  global_root = LearningOutcomeGroup.global_root_outcome_group
  global_child = LearningOutcomeGroup.create!(title: "Child", learning_outcome_group: global_root)
  OutcomeProficiency.find_or_create_default!(course)
  aligned = Rubric.create!(context: course, title: "Aligned", data: [{ id: "c2", description: "O1", points: 5,
                           learning_outcome_id: outcome.id, ratings: [{ id: "r2", description: "Full", points: 5 }] }], points_possible: 5)
  aligned.associate_with(course, course, purpose: "bookmark")
  outcome.align(aligned, course)
  outcome.align(course.discussion_topics.create!(title: "Aligned Topic", user: teacher), course)
  outcome.align(course.wiki_pages.create!(title: "Aligned Page", user: teacher), course)
  site_admin.enable_feature!(:outcomes_rollup_propagation)
  teacher.set_preference(:learning_mastery_gradebook_settings, course.global_id, "old")
end

puts({ migration: migration&.id, global_root: global_root&.id, global_child: global_child&.id, rqd_asg: rqd_asg.id, asg: asg.id, mod_asg: mod_asg.id, anon_asg: anon_asg.id, aud_rubric: aud_rubric.id, rqd: rqd.id, rqd_rubric: rqd_rubric.id, la: la.id, ghost: ghost.id, root: root.id, sub: sub.id, sub2: sub2.id, site_admin: site_admin.id, course: course.id, course2: course2.id,
       admin: admin.id, admin_p: admin_p.id, teacher: teacher.id, teacher_p: teacher_p.id,
       student: student.id, student_p: student_p.id, fr: fr.id, fr_p: fr_p.id, limited: limited.id, limited_p: limited_p.id,
       outcome: outcome.id, rubric: rubric.id, acct_rubric: acct_rubric.id, user_rubric: user_rubric.id, lors: }.to_json)
