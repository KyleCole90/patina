# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w21-submissions unregistered routes (what_if_grades + docviewer_audit_events).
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

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
ta1, ta1_p = make_user(root, "Ta One")
ta2, ta2_p = make_user(root, "Ta Two")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")

# Unweighted course with drop rule & multiple groups
course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_ta(ta1, enrollment_state: "active")
course.enroll_ta(ta2, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

g1 = course.assignment_groups.create!(name: "G1", group_weight: 0.0, rules_hash: { drop_lowest: 1 })
g2 = course.assignment_groups.create!(name: "G2", group_weight: 0.0)
a1 = course.assignments.create!(title: "A1", assignment_group: g1, grading_type: "points", points_possible: 10, workflow_state: "published")
a2 = course.assignments.create!(title: "A2", assignment_group: g1, grading_type: "points", points_possible: 20, workflow_state: "published")
a_manual = course.assignments.create!(title: "Manual", assignment_group: g1, grading_type: "points", points_possible: 10, workflow_state: "published")
a_manual.ensure_post_policy(post_manually: true)
a_exc = course.assignments.create!(title: "Excused", assignment_group: g2, grading_type: "points", points_possible: 15, workflow_state: "published")
a_unpub = course.assignments.create!(title: "Unpub", assignment_group: g2, grading_type: "points", points_possible: 10, workflow_state: "published")

sub1 = a1.grade_student(s1, grade: "5", grader: teacher)[0]
sub2 = a2.grade_student(s1, grade: "18", grader: teacher)[0]
sub_man = a_manual.grade_student(s1, grade: "7", grader: teacher)[0]
sub_exc = a_exc.grade_student(s1, excuse: true, grader: teacher)[0]
sub_unpub = a_unpub.grade_student(s1, grade: "4", grader: teacher)[0]
a_unpub.update_column(:workflow_state, "unpublished")
sub_s2 = a1.grade_student(s2, grade: "6", grader: teacher)[0]
sub1.update_column(:student_entered_score, 9.0)
sub2.update_column(:student_entered_score, 12.0)

# Weighted course
wcourse = root.courses.create!(name: "Weighted Course", workflow_state: "available", group_weighting_scheme: "percent")
wcourse.enroll_teacher(teacher, enrollment_state: "active")
wcourse.enroll_student(s1, enrollment_state: "active")
wg1 = wcourse.assignment_groups.create!(name: "WG1", group_weight: 40.0)
wg2 = wcourse.assignment_groups.create!(name: "WG2", group_weight: 60.0)
wa1 = wcourse.assignments.create!(title: "WA1", assignment_group: wg1, grading_type: "points", points_possible: 10, workflow_state: "published")
wsub1 = wa1.grade_student(s1, grade: "8", grader: teacher)[0]
wsub1.update_column(:student_entered_score, 6.0)

# Concluded course (student lacks :submit)
ccourse = root.courses.create!(name: "Concluded Course", workflow_state: "available")
ccourse.enroll_teacher(teacher, enrollment_state: "active")
ce = ccourse.enroll_student(s1, enrollment_state: "active")
ca1 = ccourse.assignments.create!(title: "CA1", grading_type: "points", points_possible: 10, workflow_state: "published")
csub1 = ca1.grade_student(s1, grade: "5", grader: teacher)[0]
ce.update_column(:workflow_state, "completed")
ccourse.update_column(:workflow_state, "completed")

# Docviewer audit events fixtures
att1 = s1.attachments.create!(context: course, content_type: "text/plain", filename: "a1.txt")
cd1 = Canvadoc.create!(document_id: "doc_att1_#{att1.id}", attachment_id: att1.id)
att2 = s1.attachments.create!(context: course, content_type: "text/plain", filename: "a2.txt")
cd2 = Canvadoc.create!(document_id: "doc_att2_#{att2.id}", attachment_id: att2.id)

a_plain = course.assignments.create!(title: "Plain", submission_types: "online_upload", workflow_state: "published")
sub_plain = a_plain.submit_homework(s1, submission_type: "online_upload", attachments: [att1])

a_anon = course.assignments.create!(title: "Anon", submission_types: "online_upload", anonymous_grading: true, workflow_state: "published")
sub_anon = a_anon.submit_homework(s1, submission_type: "online_upload", attachments: [att1])
sub_anon.update!(submitted_at: 1.hour.ago)
sub_anon = a_anon.submit_homework(s1, submission_type: "online_upload", attachments: [att2])

a_sa = course.assignments.create!(title: "StudentAnnot", submission_types: "student_annotation", annotatable_attachment: att1, anonymous_grading: true, workflow_state: "published")
sub_sa = a_sa.submissions.find_by!(user_id: s1.id)

a_mod = course.assignments.create!(title: "ModOpen", submission_types: "online_upload", moderated_grading: true, grader_count: 1, final_grader: teacher, workflow_state: "published")
sub_mod = a_mod.submit_homework(s1, submission_type: "online_upload", attachments: [att1])

a_mod_slot = course.assignments.create!(title: "ModSlotFalse", submission_types: "online_upload", moderated_grading: true, grader_count: 1, final_grader: teacher, workflow_state: "published")
a_mod_slot.moderation_graders.create!(user: ta1, anonymous_id: "12345", slot_taken: false)
sub_mod_slot = a_mod_slot.submit_homework(s1, submission_type: "online_upload", attachments: [att1])

a_mod_full = course.assignments.create!(title: "ModFull", submission_types: "online_upload", moderated_grading: true, grader_count: 1, final_grader: teacher, workflow_state: "published")
sub_mod_full = a_mod_full.submit_homework(s1, submission_type: "online_upload", attachments: [att1])
a_mod_full.grade_student(s1, grade: 10, grader: ta1, provisional: true)

a_mod_pub = course.assignments.create!(title: "ModPub", submission_types: "online_upload", moderated_grading: true, grader_count: 1, final_grader: teacher, workflow_state: "published")
sub_mod_pub = a_mod_pub.submit_homework(s1, submission_type: "online_upload", attachments: [att1])
a_mod_pub.grade_student(s1, grade: 10, grader: teacher, provisional: true)
a_mod_pub.update!(grades_published_at: Time.zone.now)

jwt_valid = Canvas::Security.create_jwt({}, nil, Canvas::Security.jwt_encryption_key, :HS512)

puts({
  root: root.id, site_admin: site_admin.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, ta1_p: ta1_p.id, ta2_p: ta2_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  admin: admin.id, teacher: teacher.id, ta1: ta1.id, ta2: ta2.id, s1: s1.id, s2: s2.id, outsider: outsider.id,
  course: course.id, wcourse: wcourse.id, ccourse: ccourse.id,
  sub1: sub1.id, sub2: sub2.id, sub_man: sub_man.id, sub_exc: sub_exc.id, sub_unpub: sub_unpub.id, sub_s2: sub_s2.id,
  wsub1: wsub1.id, csub1: csub1.id,
  sub_plain: sub_plain.id, sub_anon: sub_anon.id, sub_sa: sub_sa.id,
  sub_mod: sub_mod.id, sub_mod_slot: sub_mod_slot.id, sub_mod_full: sub_mod_full.id, sub_mod_pub: sub_mod_pub.id,
  doc1: cd1.document_id, doc2: cd2.document_id, jwt_valid: jwt_valid
}.to_json)
