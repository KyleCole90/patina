# frozen_string_literal: true

# Gate 1 seed for w21 assignments (Batch 1: show A2 observer, public show,
# group-graded download button, deleted flash redirect, confetti, custom grading
# standards, complex description HTML, syllabus tab disabled & group ties).
# Request clock: 2026-05-04 12:00 UTC.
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

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
%w[teach stu stu2 stu_conc stu_inv obs_unassoc obs_linked obs_multi other ta].each do |k|
  u, p = make_user(root, k.tr("_", " "))
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
users["stu"].update!(sortable_name: "Alpha, Stu")
users["stu2"].update!(sortable_name: "Beta, Stu2")

# --- 1. A2 observer & non-student & custom grading standard course
a2c = root.courses.create!(name: "A2 Course", workflow_state: "available")
a2c.enable_feature!(:assignments_2_student)
a2c.enroll_teacher(users["teach"], enrollment_state: "active")
a2c.enroll_student(users["stu"], enrollment_state: "active")
a2c.enroll_student(users["stu2"], enrollment_state: "active")
a2c.enroll_student(users["stu_inv"], enrollment_state: "invited")
# obs_unassoc: unassociated ObserverEnrollment + linked observer (matches assignments_spec[4:3:2:1])
a2c.enroll_user(users["obs_unassoc"], "ObserverEnrollment", section: a2c.course_sections.first, enrollment_state: "active", allow_multiple_enrollments: true)
UserObservationLink.create!(student: users["stu"], observer: users["obs_unassoc"], root_account: root)
# obs_linked: ONLY linked observer (renders A2 student view as observer)
UserObservationLink.create!(student: users["stu"], observer: users["obs_linked"], root_account: root)
# obs_multi: linked to both stu and stu2
UserObservationLink.create!(student: users["stu"], observer: users["obs_multi"], root_account: root)
UserObservationLink.create!(student: users["stu2"], observer: users["obs_multi"], root_account: root)

a2_asg = a2c.assignments.create!(title: "A2 Text", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
a2_asg.submit_homework(users["stu"], submission_type: "online_text_entry", body: "stu body")
out.merge!(a2c: a2c.id, a2_asg: a2_asg.id)

# Custom grading standard course (v2) + v1 grading standard + account default on concluded course
gs_c = root.courses.create!(name: "GS Course", workflow_state: "available")
gs_c.enable_feature!(:assignments_2_student)
gs_c.enroll_teacher(users["teach"], enrollment_state: "active")
gs_c.enroll_student(users["stu"], enrollment_state: "active")
gs2 = gs_c.grading_standards.create!(title: "Custom V2", data: [["High", 0.8], ["Mid", 0.5], ["Low", 0.0]], points_based: true, scaling_factor: 4.0)
gs_c.update!(grading_standard_id: gs2.id)
gs_asg = gs_c.assignments.create!(title: "GS Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published", grading_type: "letter_grade", grading_standard_id: gs2.id)
# v1 standard on another assignment for edit upgrade_data
gs1 = gs_c.grading_standards.create!(title: "Legacy V1", data: [["Pass", 0.7], ["Fail", 0.0]])
GradingStandard.where(id: gs1.id).update_all(version: 1, data: [["Pass", 1.0], ["Fail", 0.69]])
gs_v1_asg = gs_c.assignments.create!(title: "GS V1 Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published", grading_type: "letter_grade", grading_standard_id: gs1.id)
out.merge!(gs_c: gs_c.id, gs_asg: gs_asg.id, gs_v1_asg: gs_v1_asg.id)

# Sub-account default grading standard + concluded course
sub_acct = root.sub_accounts.create!(name: "Sub GS")
acct_gs = sub_acct.grading_standards.create!(title: "Acct GS", data: [["Good", 0.75], ["Rest", 0.0]])
sub_acct.update!(grading_standard_id: acct_gs.id)
conc_c = sub_acct.courses.create!(name: "Concluded GS", workflow_state: "completed")
conc_c.enroll_teacher(users["teach"], enrollment_state: "active")
conc_asg = conc_c.assignments.create!(title: "Conc Asg", points_possible: 5, workflow_state: "published")
out.merge!(conc_c: conc_c.id, conc_asg: conc_asg.id)

# --- 2. Public access assignments#show
pub_c = root.courses.create!(name: "Public Course", workflow_state: "available", is_public: true, is_public_to_auth_users: true)
pub_c.enroll_teacher(users["teach"], enrollment_state: "active")
pub_asg = pub_c.assignments.create!(title: "Pub Asg", points_possible: 5, workflow_state: "published", description: "<p>Public desc</p>")
pub_unpub = pub_c.assignments.create!(title: "Pub Unpub", points_possible: 5, workflow_state: "unpublished")
priv_c = root.courses.create!(name: "Private Course", workflow_state: "available", is_public: false, is_public_to_auth_users: true)
priv_c.enroll_teacher(users["teach"], enrollment_state: "active")
priv_asg = priv_c.assignments.create!(title: "Priv Asg", points_possible: 5, workflow_state: "published")
out.merge!(pub_c: pub_c.id, pub_asg: pub_asg.id, pub_unpub: pub_unpub.id, priv_c: priv_c.id, priv_asg: priv_asg.id)

# --- 3. Group-graded download button
gc_c = root.courses.create!(name: "Group DL", workflow_state: "available")
gc_c.enroll_teacher(users["teach"], enrollment_state: "active")
gc_c.enroll_student(users["stu"], enrollment_state: "active")
gc_c.enroll_student(users["stu2"], enrollment_state: "active")
conc_enr = gc_c.enroll_student(users["stu_conc"], enrollment_state: "active")
conc_enr.conclude
gcat = gc_c.group_categories.create!(name: "Teams")
g1 = gcat.groups.create!(name: "Team 1", context: gc_c)
g1.add_user(users["stu"])
g1.add_user(users["stu_conc"])
g2 = gcat.groups.create!(name: "Team 2", context: gc_c)
g2.add_user(users["stu_conc"])

ga_empty = gc_c.assignments.create!(title: "Grp Empty", submission_types: "online_url", points_possible: 10, workflow_state: "published", group_category: gcat, grade_group_students_individually: false)
ga_active = gc_c.assignments.create!(title: "Grp Active", submission_types: "online_url", points_possible: 10, workflow_state: "published", group_category: gcat, grade_group_students_individually: false)
ga_active.submissions.find_by!(user: users["stu"]).update!(submission_type: "online_url", url: "https://example.com")
ga_conc = gc_c.assignments.create!(title: "Grp Concluded Only", submission_types: "online_url", points_possible: 10, workflow_state: "published", group_category: gcat, grade_group_students_individually: false)
ga_conc.submissions.find_by!(user: users["stu_conc"]).update!(submission_type: "online_url", url: "https://example.com")
ga_ungrp = gc_c.assignments.create!(title: "Grp Ungrouped", submission_types: "online_url", points_possible: 10, workflow_state: "published", group_category: gcat, grade_group_students_individually: false)
ga_ungrp.submissions.find_by!(user: users["stu2"]).update!(submission_type: "online_url", url: "https://example.com")
out.merge!(gc_c: gc_c.id, ga_empty: ga_empty.id, ga_active: ga_active.id, ga_conc: ga_conc.id, ga_ungrp: ga_ungrp.id)

# --- 4. Misc: deleted flash, confetti, complex description HTML, syllabus tab disabled & group ties
root.enable_feature!(:confetti_for_assignments)
mc = root.courses.create!(name: "Misc Course", workflow_state: "available", group_weighting_scheme: "percent")
mc.enroll_teacher(users["teach"], enrollment_state: "active")
mc.enroll_student(users["stu"], enrollment_state: "active")
att = Attachment.create!(context: mc, filename: "doc.txt", uploaded_data: StringIO.new("hi"))
m_del = mc.assignments.create!(title: "Deleted Asg", points_possible: 5, workflow_state: "published")
m_del.destroy!
m_desc = mc.assignments.new(title: "Complex Desc", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published",
                            description: "<p>See <a href=\"/courses/#{mc.id}/files/#{att.id}/download\">file</a></p>")
m_desc.saving_user = users["teach"]
m_desc.save!
# Tied positions in assignment groups for syllabus ICU tie-breaking
mc.assignment_groups.create!(name: "Zeta", position: 2, group_weight: 30)
mc.assignment_groups.create!(name: "Alpha", position: 2, group_weight: 20)
mc.assignment_groups.create!(name: "éclair", position: 2, group_weight: 10)
out.merge!(mc: mc.id, m_del: m_del.id, m_desc: m_desc.id)

# Syllabus tab disabled course
tab_c = root.courses.create!(name: "No Syl Tab", workflow_state: "available")
tab_c.enroll_teacher(users["teach"], enrollment_state: "active")
tab_c.enroll_student(users["stu"], enrollment_state: "active")
tab_c.tab_configuration = [{ id: Course::TAB_SYLLABUS, hidden: true }]
tab_c.save!
out[:tab_c] = tab_c.id

puts out.to_json
