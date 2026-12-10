# frozen_string_literal: true

# Seeds fixtures for Wave E3 Gate 1 checks:
# - legacy Turnitin signed MD5 report URL + external report redirect
# - submission_comments PDF edge cases (unknown page_size, HTML, long wrapped)
# - grade_summary legacy rubric partial (non_scoring_rubrics off) + attachment + turnitin_data
# - speedgrader rubric_assessments#create group assignment + use_for_grading + graded_anonymously
# - speedgrader provisional_grades#publish with late_policy
# - submissions_api#update (provisional on non-moderated, moderated unpub, HTML comment, rubric save_comment)
# - submissions#update web comment (group_comment, HTML comment, provisional=false, student self-comment)
# - gradebooks#update_submission (comment param, graded_anonymously, async_grade_group)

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
root.update!(default_time_zone: "UTC", turnitin_account_id: "12345", settings: { enable_turnitin: true })
root.turnitin_shared_secret = "shared_tii_secret"
root.save!
root.disable_feature!(:non_scoring_rubrics)
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin E3")
site_admin.account_users.create!(user: admin)
t1, t1_p = make_user(root, "Teacher E3")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")

course = root.courses.create!(name: "Wave E3 Course", course_code: "WE3", workflow_state: "available")
course.enroll_teacher(t1, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course.create_late_policy!(late_submission_deduction_enabled: true, late_submission_deduction: 5, late_submission_interval: "day")

# Group category & group
gc = course.group_categories.create!(name: "E3 Groups")
grp = gc.groups.create!(name: "Team Alpha", context: course)
grp.add_user(s1)
grp.add_user(s2)

# Regular assignment with Turnitin data, attachment, rubric assessment, and PDF comments
asg = course.assignments.create!(
  title: "Turnitin Rubric HW",
  points_possible: 100,
  workflow_state: "published",
  submission_types: "online_text_entry,online_upload",
  turnitin_enabled: true,
  turnitin_settings: { originality_report_visibility: "immediate" }
)
rubric = course.rubrics.create!(
  title: "E3 Rubric",
  points_possible: 100,
  data: [
    { id: "crit_1", description: "Quality", long_description: "", points: 100.0,
      ratings: [
        { id: "r_hi", description: "Full", long_description: "", points: 100.0 },
        { id: "r_lo", description: "None", long_description: "", points: 0.0 }
      ] }
  ]
)
ra_assoc = rubric.associate_with(asg, course, purpose: "grading", use_for_grading: true)

att = Attachment.create!(context: s1, filename: "essay.txt", display_name: "essay.txt", content_type: "text/plain", uploaded_data: StringIO.new("hello world"))
sub1 = asg.find_or_create_submission(s1)
sub1.update!(
  submission_type: "online_upload",
  workflow_state: "graded",
  submitted_at: 1.day.ago,
  graded_at: 1.hour.ago,
  grader: t1,
  score: 90.0,
  grade: "90",
  attachment_ids: att.id.to_s,
  turnitin_data: {
    "attachment_#{att.id}" => {
      similarity_score: 12.0,
      state: "acceptable",
      object_id: "99887766",
      status: "scored"
    }
  }
)
ra_assoc.assess(user: s1, assessor: t1, artifact: sub1, assessment: { assessment_type: "grading", criterion_crit_1: { points: 90, comments: "Nice work" } })
sub1.add_comment(author: t1, comment: "<p>Hello <b>bold</b> world with a very long sentence that definitely wraps beyond eighty characters in the generated PDF document</p>")

# Group assignment (graded as group) with rubric
asg_grp = course.assignments.create!(
  title: "Group Rubric HW",
  points_possible: 20,
  workflow_state: "published",
  submission_types: "online_text_entry",
  group_category: gc,
  grade_group_students_individually: false
)
ra_grp = rubric.associate_with(asg_grp, course, purpose: "grading", use_for_grading: true)
asg_grp.find_or_create_submission(s1).update!(group: grp, submission_type: "online_text_entry", body: "team work", submitted_at: 1.hour.ago, workflow_state: "submitted")
asg_grp.find_or_create_submission(s2).update!(group: grp, submission_type: "online_text_entry", body: "team work", submitted_at: 1.hour.ago, workflow_state: "submitted")

# Moderated assignment (unpublished grades, with a selected provisional grade for publish test)
asg_mod = course.assignments.create!(
  title: "Mod E3",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  moderated_grading: true,
  grader_count: 2,
  final_grader: t1
)
sub_mod1 = asg_mod.find_or_create_submission(s1)
asg_mod.grade_student(s1, grader: t1, grade: "9", provisional: true)
pg = sub_mod1.reload.provisional_grades.first

def tok(u, p)
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w21-e3")
  { token: t.full_token, user_id: u.id, login: p.unique_id }
end

puts JSON.generate({
  root: root.id,
  course: course.id,
  asg: asg.id,
  asg_grp: asg_grp.id,
  asg_mod: asg_mod.id,
  ra_assoc: ra_assoc.id,
  ra_grp: ra_grp.id,
  att: att.id,
  sub1: sub1.id,
  pg: pg.id,
  admin: admin.id, admin_p: admin_p.id,
  t1: t1.id, t1_p: t1_p.id,
  s1: s1.id, s1_p: s1_p.id,
  s2: s2.id, s2_p: s2_p.id,
  users: {
    admin: tok(admin, admin_p),
    t1: tok(t1, t1_p),
    s1: tok(s1, s1_p),
    s2: tok(s2, s2_p),
  }
})
