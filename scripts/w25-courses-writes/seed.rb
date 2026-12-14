# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w25-courses-writes gate 1. Prints one JSON line of ids.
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
Account.clear_special_account_cache!(force: true)

def make_user(root, name, sis: nil, tz: nil)
  u = User.create!(name:, workflow_state: "registered")
  u.update!(time_zone: tz) if tz
  p = u.pseudonyms.create!(
    account: root,
    unique_id: "#{name.downcase.tr(" ", ".")}@example.com",
    sis_user_id: sis,
    password: "password123",
    password_confirmation: "password123"
  )
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One", tz: "America/Denver")
teacher2, teacher2_p = make_user(root, "Teacher Two")
student, student_p = make_user(root, "Student One")
student2, student2_p = make_user(root, "Student Two")
observer, observer_p = make_user(root, "Observer One")
outsider, outsider_p = make_user(root, "Out Sider")
newbie, newbie_p = make_user(root, "New Bie")
UserObservationLink.create!(student: newbie, observer:, root_account: root)

sub = root.sub_accounts.create!(name: "Sub")

# A: ADHOC override, final grader
a = sub.courses.create!(name: "Course A", workflow_state: "available")
a.enroll_teacher(teacher, enrollment_state: "active")
t2e = a.enroll_teacher(teacher2, enrollment_state: "active")
se = a.enroll_student(student, enrollment_state: "active")
s2e = a.enroll_student(student2, enrollment_state: "active")
asg = a.assignments.create!(title: "Adhoc", workflow_state: "published", points_possible: 10, only_visible_to_overrides: true)
ov = asg.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.utc(2027, 1, 1), due_at_overridden: true)
ov.assignment_override_students.create!(user: student)
asg2 = a.assignments.create!(title: "Shared", workflow_state: "published", points_possible: 10)
ov2 = asg2.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.utc(2027, 1, 2), due_at_overridden: true)
ov2.assignment_override_students.create!(user: student)
ov2.assignment_override_students.create!(user: student2)
mod = a.assignments.create!(title: "Moderated", workflow_state: "published", points_possible: 10,
                            moderated_grading: true, grader_count: 1, final_grader: teacher2)

# P: paces with Course Pacing overrides
root.enable_feature!(:course_pace_remove_overrides_on_disable)
pc = root.courses.create!(name: "Paced", workflow_state: "available")
pc.enable_course_paces = true
pc.save!
pc.enroll_teacher(teacher, enrollment_state: "active")
pc.enroll_student(student, enrollment_state: "active")
pasg = pc.assignments.create!(title: "Paced asg", workflow_state: "published", points_possible: 5)
pov = pasg.assignment_overrides.create!(set_type: "ADHOC", title: "Course Pacing", due_at: Time.utc(2027, 2, 1), due_at_overridden: true)
pov.assignment_override_students.create!(user: student)
pov_del = pasg.assignment_overrides.create!(set_type: "ADHOC", title: "Course Pacing", due_at: Time.utc(2027, 2, 2), due_at_overridden: true)
pov_del.update_columns(workflow_state: "deleted")

# D: delete with enrollments, one user missing associations
d = sub.courses.create!(name: "Doomed", workflow_state: "available")
d.enroll_teacher(teacher, enrollment_state: "active")
d.enroll_student(student2, enrollment_state: "active")
UserAccountAssociation.where(user_id: student2.id).delete_all

# C: conclude with appointment participants and a temporary enrollment
c = root.courses.create!(name: "Concludable", workflow_state: "available")
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")
ag = AppointmentGroup.create!(title: "Office", contexts: [c], new_appointments: [[Time.utc(2027, 3, 1, 10), Time.utc(2027, 3, 1, 11)]])
ag.publish!
ag.appointments.first.reserve_for(student, teacher)

# T: temporary enrollment past its end, then a date change
root.enable_feature!(:temporary_enrollments)
tc = root.courses.create!(name: "Temp", workflow_state: "available")
tc.enroll_teacher(teacher, enrollment_state: "active")
pairing = TemporaryEnrollmentPairing.create!(root_account: root, created_by: admin, ending_enrollment_state: "completed")
te = tc.enroll_user(student2, "StudentEnrollment", enrollment_state: "active",
                                                   temporary_enrollment_source_user_id: teacher.id,
                                                   temporary_enrollment_pairing_id: pairing.id,
                                                   start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2026, 6, 1))

# E: enroll_users targets
e = root.courses.create!(name: "Enroll", workflow_state: "available")
e.enroll_teacher(teacher, enrollment_state: "active")
deleted_e = e.enroll_student(student2, enrollment_state: "active")
deleted_e.destroy
xl_src = root.courses.create!(name: "Xlist Source", workflow_state: "available")
xl_sec = xl_src.course_sections.create!(name: "Xlisted")
xl_e = xl_src.enroll_student(student, enrollment_state: "completed", section: xl_sec)
xl_sec.crosslist_to_course(e)
fake = e.student_view_student
nodef = root.courses.create!(name: "No Default", workflow_state: "available")
nodef.enroll_teacher(teacher, enrollment_state: "active")
nodef.course_sections.update_all(default_section: false)
web_conf_course = e

# S: syllabus / conditional release
sy = root.courses.create!(name: "Syllabus", workflow_state: "available")
sy.enroll_teacher(teacher, enrollment_state: "active")
cr_on = root.courses.create!(name: "CR on", workflow_state: "available")
cr_on.conditional_release = true
cr_on.save!
cr_on.enroll_teacher(teacher, enrollment_state: "active")

# term with a temporary enrollment course
term = root.enrollment_terms.create!(name: "Term X", start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2027, 1, 1))
tc.update!(enrollment_term: term)

# SV: a test student enrolled before a second section was added
sv = root.courses.create!(name: "Student View", workflow_state: "available")
sv.enroll_teacher(teacher, enrollment_state: "active")
sv.student_view_student
sv.course_sections.create!(name: "Second")
sv_asg = sv.assignments.create!(title: "SV asg", workflow_state: "published", points_possible: 3)

# RS: a deleted student enrollment with deleted submissions and scores
rs = root.courses.create!(name: "Restore", workflow_state: "available")
rs.enroll_teacher(teacher, enrollment_state: "active")
rse = rs.enroll_student(outsider, enrollment_state: "active")
rs_asg = rs.assignments.create!(title: "RS asg", workflow_state: "published", points_possible: 10)
rs_asg.grade_student(outsider, grade: "7", grader: teacher)
rs_asg2 = rs.assignments.create!(title: "RS asg2", workflow_state: "published", points_possible: 10)
rse.update_columns(workflow_state: "deleted")
Submission.where(user_id: outsider.id, assignment_id: [rs_asg.id, rs_asg2.id]).update_all(workflow_state: "deleted")
Score.where(enrollment_id: rse.id).update_all(workflow_state: "deleted")

token = ->(u) { "#{u.id}_#{Digest::SHA256.hexdigest(u.uuid)}" }

additional = {}
unless %w[all course cb enroll].include?(ENV["CASESET"])
  sec = sy.course_sections.create!(name: "Remove")
  sy.enroll_student(student, section: sec, enrollment_state: "rejected")
  work = sy.assignments.create!(title: "Due", workflow_state: "published")
  work.assignment_overrides.create!(set: sec, due_at: Time.utc(2027,1,1), due_at_overridden: true)
  UserPreferenceValue.create!(user: teacher, key: "gradebook_settings", sub_key: sy.global_id, value: {"filter_rows_by" => {"section_id" => sec.id.to_s}})
  foreign = Account.create!(name: "Foreign")
  visitor, visitor_p = make_user(foreign, "Visitor")
  root.allow_self_enrollment!
  sy.update!(self_enrollment: true, self_enrollment_code: "ABCDEF")
  fr = root.courses.create!(name: "French", locale: "fr", workflow_state: "available")
  fr.enroll_teacher(teacher, enrollment_state: "active")
  site, site_p = make_user(root, "Site")
  Account.site_admin.account_users.create!(user: site)
  future = root.courses.create!(name: "Future", workflow_state: "claimed", restrict_enrollments_to_course_dates: true, start_at: Time.utc(2027, 2, 1))
  future.enroll_teacher(teacher, enrollment_state: "active")
  future.enroll_student(student, enrollment_state: "creation_pending")
  dated = root.courses.create!(name: "Dated", workflow_state: "available", start_at: Time.utc(2026,1,1), conclude_at: Time.utc(2027,1,1))
  dated.enroll_teacher(teacher, enrollment_state: "active")
  dated.update_column(:tab_configuration, [{"id" => 1, "hidden" => true}])
  mastery = cr_on.assignments.create!(title: "Mastery", workflow_state: "published", only_visible_to_overrides: true)
  mastery.assignment_overrides.create!(set_type: "Noop", set_id: 1)
  k5 = root.sub_accounts.create!(name: "K5")
  k5.settings[:enable_as_k5_account] = true
  k5.save!
  home = k5.courses.create!(name: "Home", workflow_state: "available", homeroom_course: true, restrict_enrollments_to_course_dates: true, start_at: Time.utc(2026,1,1))
  subject = k5.courses.create!(name: "Subject", workflow_state: "available")
  subject.enroll_teacher(teacher, enrollment_state: "active")
  page = sy.wiki_pages.create!(wiki: sy.wiki, title: "Old page", editing_roles: "teachers", user: teacher)
  page.update_column(:revised_at, nil)
  react = root.courses.create!(name: "Reactivate", workflow_state: "available")
  react.enroll_teacher(teacher, enrollment_state: "active")
  react.course_sections.create!(name: "Other")
  react_student = react.student_view_student
  react_student.enrollments.last.update_column(:workflow_state, "deleted")
  additional = {
    future: future.id, dated: dated.id, home: home.id, subject: subject.id, react: react.id,
    sec: sec.id, fr: fr.default_section.id, visitor_p: visitor_p.id, site_p: site_p.id, foreign: foreign.id
  }
end

if ENV["CASESET"] == "missing_role"
  Role.where(root_account_id: root.id, name: "StudentEnrollment").update_all(workflow_state: "deleted")
end

if ENV["CASESET"] == "extra"
  sv.assignments.first.grade_student(sv.student_view_student, grade: "2", grader: teacher)
  g = sy.groups.create!(name: "Study")
  g.add_user(student)
  g.add_user(teacher)
  student.update!(show_user_services: true)
  UserService.create!(user: student, service: "diigo", service_user_id: "study", service_user_name: "study")
  PluginSetting.create!(name: 'diigo', settings: {api_key: 'example'})
  future.update!(restrict_student_future_view: true)
  additional.merge!(group: g.id)
end

if ENV["CASESET"] == "supplement"
  foreign.update!(default_locale: "fr")
  foreign.account_users.create!(user: visitor)
  locale_course = foreign.courses.create!(name: "Local", workflow_state: "available")
  sec_fr = locale_course.course_sections.create!(name: "Cours")
  closed = root.courses.create!(name: "Closed", workflow_state: "completed")
  created = root.courses.create!(name: "Created", workflow_state: "created")
  root.settings[:open_registration] = true
  root.save!
  notified = root.courses.create!(name: "Registration", workflow_state: "available")
  notified.enroll_teacher(teacher, enrollment_state: "active")
  Notification.create!(name: "Enrollment Registration", category: "Registration")
  additional.merge!(fr_root: sec_fr.id, closed: closed.id, created: created.id, notified: notified.id)
end

puts({
  root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, teacher2_p: teacher2_p.id,
  student_p: student_p.id, student2_p: student2_p.id, outsider_p: outsider_p.id, outsider: outsider.id,
  a: a.id, se: se.id, s2e: s2e.id, t2e: t2e.id, asg: asg.id, ov: ov.id, ov2: ov2.id, mod: mod.id,
  pc: pc.id, d: d.id, c: c.id, tc: tc.id, te: te.id, e: e.id, nodef: nodef.id, xl_sec: xl_sec.id,
  sy: sy.id, cr_on: cr_on.id, term: term.id, sv: sv.id, rs: rs.id, sub: sub.id,
  tok_student: token.call(student), tok_student2: token.call(student2), tok_fake: token.call(fake),
  tok_newbie: token.call(newbie), tok_outsider: token.call(outsider)
}.merge(additional).to_json)
