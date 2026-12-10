# frozen_string_literal: true

# Seeds fixtures for Wave C (SpeedGrader / Moderation / RubricAssessments):
# - speed_grader HTML with kaltura, non_scoring_rubrics + OutcomeProficiency, rce_lite, student_group_filter
# - speed_grader.json with student_group_filter
# - rubric_assessments#create error paths (missing assessment_type, max_graders_reached, final without non-final pg)
# - provisional_grades#bulk_select missing moderation selection
# - moderation_set#index invalid page=0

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
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
root.enable_feature!(:non_scoring_rubrics)
root.enable_feature!(:rce_lite_enabled_speedgrader_comments)
root.enable_feature!(:filter_speed_grader_by_student_group)
Account.clear_special_account_cache!(force: true)

# Active OutcomeProficiency on root account
prof = OutcomeProficiency.find_or_create_default!(root)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

t1, t1_p = make_user(root, "Teacher One")
t2, t2_p = make_user(root, "Teacher Two")
t3, t3_p = make_user(root, "Teacher Three")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")

# Course 1: kaltura + outcome_proficiency + rce_lite + student_group_filter
c_sg = root.courses.create!(name: "SG Filter Course", course_code: "SGF1", workflow_state: "available")
c_sg.settings = c_sg.settings.merge(filter_speed_grader_by_student_group: true)
c_sg.save!
c_sg.enroll_teacher(t1, enrollment_state: "active")
c_sg.enroll_student(s1, enrollment_state: "active")
c_sg.enroll_student(s2, enrollment_state: "active")

cat = c_sg.group_categories.create!(name: "SG Groups")
g1 = cat.groups.create!(name: "Group Alpha", context: c_sg)
g2 = cat.groups.create!(name: "Group Beta", context: c_sg)
g1.add_user(s1)
g2.add_user(s2)

a_sg = c_sg.assignments.create!(
  title: "SG Assignment",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
a_sg.find_or_create_submission(s1)
a_sg.find_or_create_submission(s2)

# Course 2: moderated grading + rubrics
c_mod = root.courses.create!(name: "Mod Course", course_code: "MOD1", workflow_state: "available")
c_mod.enroll_teacher(t1, enrollment_state: "active")
c_mod.enroll_teacher(t2, enrollment_state: "active")
c_mod.enroll_teacher(t3, enrollment_state: "active")
c_mod.enroll_student(s1, enrollment_state: "active")
c_mod.enroll_student(s2, enrollment_state: "active")

a_mod = c_mod.assignments.create!(
  title: "Moderated Essay",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  moderated_grading: true,
  grader_count: 1,
  final_grader: t1
)
sub_s1 = a_mod.find_or_create_submission(s1)
sub_s2 = a_mod.find_or_create_submission(s2)

# t2 claims the 1 grader slot on a_mod and scores s1 (creating a provisional grade)
a_mod.create_moderation_grader(t2, occupy_slot: true)
pg_s1 = sub_s1.provisional_grades.create!(scorer: t2, score: 8, grade: "8", final: false)
# Intentionally remove ModeratedGrading::Selection for s1 so bulk_select hits missing selection
a_mod.moderated_grading_selections.where(student_id: s1.id).delete_all

rubric = c_mod.rubrics.create!(
  title: "Mod Rubric",
  points_possible: 10,
  data: [
    {
      id: "crit_1",
      description: "Quality",
      points: 10,
      ratings: [
        { id: "r_high", description: "Good", points: 10 },
        { id: "r_low", description: "Low", points: 0 }
      ]
    }
  ]
)
ra_assoc = rubric.associate_with(a_mod, c_mod, purpose: "grading", use_for_grading: true)

def tok(u, p)
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w21-sg-c")
  { token: t.full_token, user_id: u.id, login: p.unique_id }
end

puts JSON.generate({
  root: root.id,
  c_sg: c_sg.id,
  a_sg: a_sg.id,
  g1: g1.id,
  g2: g2.id,
  c_mod: c_mod.id,
  a_mod: a_mod.id,
  ra_assoc: ra_assoc.id,
  pg_s1: pg_s1.id,
  prof: prof.id,
  t1: t1.id,
  t1_p: t1_p.id,
  t2: t2.id,
  t2_p: t2_p.id,
  t3: t3.id,
  t3_p: t3_p.id,
  s1: s1.id,
  s1_p: s1_p.id,
  s2: s2.id,
  s2_p: s2_p.id,
  users: {
    t1: tok(t1, t1_p),
    t2: tok(t2, t2_p),
    t3: tok(t3, t3_p),
    s1: tok(s1, s1_p),
  }
})
