# frozen_string_literal: true

# Gate 1 seed for w25 assignments. Request clock: 2026-05-04 12:00 UTC.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, locale = nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
%w[teach stu stu2 a2en outsider].each do |k|
  u, p = make_user(root, k)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
course = root.courses.create!(name: "W25", workflow_state: "available")
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
course.enroll_student(users["stu2"], enrollment_state: "active")
out[:course] = course.id

def rubric_for(course, title, points)
  course.rubrics.create!(title:, points_possible: points, data: [{ id: "c1", description: "Crit", points:, ratings: [{ id: "r1", description: "Full", points: }, { id: "r2", description: "None", points: 0 }] }])
end

# --- destroys: rubric points differ, duplicate grading associations
def points_asg(course, title, users, graded)
  a = course.assignments.create!(title:, points_possible: 9, submission_types: "online_text_entry")
  rubric_for(course, "#{title} rubric", 2).associate_with(a, course, purpose: "grading", use_for_grading: false)
  a.rubric_association.update_columns(use_for_grading: true)
  a.grade_student(users["stu"], grade: "7", grader: users["teach"]) if graded
  a
end
out[:pts_bare] = points_asg(course, "Points bare", users, false).id
out[:pts_graded] = points_asg(course, "Points graded", users, true).id
pf = course.assignments.create!(title: "Points pf", points_possible: 9, grading_type: "pass_fail", submission_types: "online_text_entry")
rubric_for(course, "pf rubric", 4).associate_with(pf, course, purpose: "grading", use_for_grading: false)
pf.rubric_association.update_columns(use_for_grading: true)
pf.grade_student(users["stu"], grade: "complete", grader: users["teach"])
out[:pts_pf] = pf.id

dup = course.assignments.create!(title: "Dupes", points_possible: 3, submission_types: "online_text_entry")
r1 = rubric_for(course, "Dup one", 3)
r2 = rubric_for(course, "Dup two", 3)
r1.associate_with(dup, course, purpose: "grading", use_for_grading: true)
RubricAssociation.suspend_callbacks(:assert_uniqueness) do
  r2.associate_with(dup, course, purpose: "grading", use_for_grading: true)
end
out[:dupes] = dup.id
shared = rubric_for(course, "Dup shared", 3)
dup2 = course.assignments.create!(title: "Dupes shared", points_possible: 3, submission_types: "online_text_entry")
other = course.assignments.create!(title: "Other", points_possible: 3, submission_types: "online_text_entry")
shared.associate_with(other, course, purpose: "grading", use_for_grading: true)
rubric_for(course, "Dup first", 3).associate_with(dup2, course, purpose: "grading", use_for_grading: true)
RubricAssociation.suspend_callbacks(:assert_uniqueness) do
  shared.associate_with(dup2, course, purpose: "grading", use_for_grading: true)
end
dup2.grade_student(users["stu"], grade: "2", grader: users["teach"])
out[:dupes_shared] = dup2.id

# --- show pages
fr, fr_p = make_user(root, "frstu", "fr")
course.enroll_student(fr, enrollment_state: "active")
out[:fr] = fr.id
out[:fr_p] = fr_p.id
inv, inv_p = make_user(root, "invstu", "fr")
course.enroll_student(inv, enrollment_state: "invited")
out[:inv_p] = inv_p.id
a2c = root.courses.create!(name: "A2", workflow_state: "available")
a2c.enable_feature!(:assignments_2_student)
a2c.enroll_teacher(users["teach"], enrollment_state: "active")
a2c.enroll_student(fr, enrollment_state: "active")
a2c.enroll_student(users["a2en"], enrollment_state: "active")
a2c.enroll_student(inv, enrollment_state: "invited")
out[:a2c] = a2c.id
out[:a2_asg] = a2c.assignments.create!(title: "A2 plain", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published").id
a2s = a2c.assignments.create!(title: "A2 sub", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
a2c.context_modules.create!(name: "A2 mod").add_item(type: "assignment", id: a2s.id)
a2s.submit_homework(fr, body: "fait")
out[:a2_sub] = a2s.id
out[:a2_anon] = a2c.assignments.create!(title: "A2 anon", points_possible: 5, submission_types: "online_text_entry", peer_reviews: true, anonymous_peer_reviews: true, workflow_state: "published").id

tool = course.context_external_tools.create!(name: "Tool", consumer_key: "key", shared_secret: "secret", url: "http://tool.example.com/launch", privacy_level: "anonymous")
def tool_asg(course, tool, title, **attrs)
  a = course.assignments.create!(title:, points_possible: 10, submission_types: "external_tool", workflow_state: "published", **attrs)
  a.build_external_tool_tag(url: tool.url, new_tab: false, content: tool).save!
  a
end
out[:tool_attempts] = tool_asg(course, tool, "Tool attempts", allowed_attempts: 3).id
out[:tool_plain] = tool_asg(course, tool, "Tool plain").id
out[:tool_future] = tool_asg(course, tool, "Tool future", unlock_at: Time.utc(2026, 6, 1), due_at: Time.utc(2026, 6, 10)).id
out[:tool_past] = tool_asg(course, tool, "Tool past", due_at: Time.utc(2026, 4, 1), lock_at: Time.utc(2026, 4, 2)).id
dual, dual_p = make_user(root, "dual")
course.enroll_teacher(dual, enrollment_state: "active")
course.enroll_student(dual, enrollment_state: "active", allow_multiple_enrollments: true)
out[:dual_p] = dual_p.id

hw = course.context_external_tools.create!(name: "HW Tool", consumer_key: "key", shared_secret: "secret", url: "http://tool.example.com/launch2",
  privacy_level: "anonymous", settings: { homework_submission: { url: "http://tool.example.com/hw", text: "HW" } })
out[:hw_asg] = course.assignments.create!(title: "Upload", points_possible: 5, submission_types: "online_upload,online_url", workflow_state: "published").id

# --- peer reviews page with differentiated visibility
pr = course.assignments.create!(title: "PR DA", points_possible: 5, submission_types: "online_text_entry", peer_reviews: true, only_visible_to_overrides: true, workflow_state: "published")
ov = pr.assignment_overrides.create!(set_type: "ADHOC")
ov.assignment_override_students.create!(user: users["stu"])
pr.submit_homework(users["stu"], body: "mine")
out[:pr_da] = pr.id
prm = course.assignments.create!(title: "PR mod", points_possible: 5, submission_types: "online_text_entry", peer_reviews: true, workflow_state: "published")
mod = course.context_modules.create!(name: "Unit")
mod.add_item(type: "assignment", id: prm.id)
mov = mod.assignment_overrides.create!(set_type: "ADHOC")
mov.assignment_override_students.create!(user: users["stu2"])
prm.submit_homework(users["stu"], body: "a")
prm.submit_homework(users["stu2"], body: "b")
out[:pr_mod] = prm.id

# --- classic pages in a locale
frt, frt_p = make_user(root, "frteach", "fr")
course.enroll_teacher(frt, enrollment_state: "active")
out[:frteach_p] = frt_p.id
full = course.assignments.create!(title: "Full", points_possible: 12.5, submission_types: "online_text_entry", allowed_attempts: 3,
  unlock_at: Time.utc(2026, 5, 4, 10), lock_at: Time.utc(2026, 5, 4, 15, 30), due_at: Time.utc(2026, 5, 4, 15), workflow_state: "published")
rubric = course.rubrics.create!(title: "Rub", user: users["teach"], points_possible: 12.5, data: [
  { id: "c1", description: "Clarity", long_description: "", points: 2.5, ratings: [{ id: "r1", description: "Good", points: 2.5 }, { id: "r2", description: "Bad", points: 0 }] },
  { id: "c2", description: "Depth", long_description: "", points: 10, mastery_points: 3.0, ratings: [{ id: "r3", description: "Full", points: 10 }, { id: "r4", description: "None", points: 0 }] }
])
assoc = rubric.associate_with(full, course, purpose: "grading", use_for_grading: true)
fsub = full.submit_homework(fr, body: "mon texte")
full.grade_student(fr, grade: "7.5", grader: users["teach"])
fsub.reload.add_comment(author: users["teach"], comment: "Bien")
assoc.assess(user: fr, assessor: users["teach"], artifact: fsub.reload, assessment: { assessment_type: "grading", criterion_c1: { points: 2.5 }, criterion_c2: { points: 5 } })
out[:full] = full.id
pct = course.assignments.create!(title: "Pct", points_possible: 10, grading_type: "percent", submission_types: "online_text_entry", workflow_state: "published")
pct.submit_homework(fr, body: "x")
pct.grade_student(fr, grade: "85.5%", grader: users["teach"])
out[:pct] = pct.id
pf = course.assignments.create!(title: "PF", points_possible: 10, grading_type: "pass_fail", submission_types: "online_upload", allowed_extensions: %w[pdf docx txt], workflow_state: "published")
pf.grade_student(fr, grade: "complete", grader: users["teach"])
out[:pf_fr] = pf.id
out[:fr_locked] = course.assignments.create!(title: "Locked", points_possible: 5, submission_types: "online_text_entry", lock_at: Time.utc(2026, 4, 1), workflow_state: "published").id

puts out.to_json
