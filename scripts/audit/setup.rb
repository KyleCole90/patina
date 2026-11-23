# frozen_string_literal: true
# Seeds canvas_test_<slot> with a rich world for the audit HTTP parity gate
# (authentication, course, and grade_change audit endpoints).
# Prints JSON with IDs, tokens, and timestamps to stdout.

require "json"

def token_for(user, root_account)
  dev_key = DeveloperKey.default
  token = user.access_tokens.create!(developer_key: dev_key, purpose: "audit_http_diff")
  token.full_token
end

run_id = SecureRandom.hex(4)
Setting.set("enable_page_views", "db")
Course.where(sis_source_id: "audit_sis_course").update_all(sis_source_id: nil)
Account.where(sis_source_id: "audit_sub_sis").update_all(sis_source_id: nil)
root = Account.default
site_admin = Account.site_admin
sub_account = root.sub_accounts.create!(name: "Audit Sub Account", root_account: root, sis_source_id: "audit_sub_sis")
other_root = Account.create!(name: "Other Root Account")
deleted_root = Account.create!(name: "Deleted Root Account")
deleted_root.destroy!

# Users
sa_user = User.create!(name: "Audit Site Admin")
sa_user.pseudonyms.create!(account: site_admin, unique_id: "audit_sa_#{run_id}@example.com")
site_admin.account_users.create!(user: sa_user)

admin_user = User.create!(name: "Audit Root Admin")
admin_user.pseudonyms.create!(account: root, unique_id: "audit_admin_#{run_id}@example.com")
root.account_users.create!(user: admin_user)

# Custom role with only view_statistics (no read_sis / manage_sis)
stats_role = Role.create!(name: "AuditStatsOnly_#{run_id}", base_role_type: "AccountMembership", account: root)
RoleOverride.manage_role_override(root, stats_role, "view_statistics", override: true)
RoleOverride.manage_role_override(root, stats_role, "read_sis", override: false)
RoleOverride.manage_role_override(root, stats_role, "manage_sis", override: false)
stats_user = User.create!(name: "Audit Stats Admin")
stats_user.pseudonyms.create!(account: root, unique_id: "audit_stats_#{run_id}@example.com")
root.account_users.create!(user: stats_user, role: stats_role)

teacher = User.create!(name: "Audit Teacher")
teacher.pseudonyms.create!(account: root, unique_id: "audit_teacher_#{run_id}@example.com")

ta_limited = User.create!(name: "Audit Limited TA")
ta_limited.pseudonyms.create!(account: root, unique_id: "audit_ta_#{run_id}@example.com")

student1 = User.create!(name: "Audit Student One")
ap = root.authentication_providers.create!(auth_type: "saml", workflow_state: "active")
p1 = student1.pseudonyms.create!(
  account: root,
  unique_id: "audit_s1_#{run_id}@example.com",
  sis_user_id: "sis_s1_#{run_id}",
  integration_id: "int_s1_#{run_id}",
  authentication_provider: ap
)
p1_other = student1.pseudonyms.create!(account: other_root, unique_id: "audit_s1_other_#{run_id}@example.com")

# Admin on other_root only (for partial-account authentication audit for_user)
other_admin = User.create!(name: "Other Root Admin")
other_admin.pseudonyms.create!(account: other_root, unique_id: "audit_other_admin_#{run_id}@example.com")
other_root.account_users.create!(user: other_admin)

student2 = User.create!(name: "Audit Student Two")
student2.pseudonyms.create!(account: root, unique_id: "audit_s2_#{run_id}@example.com")

outsider = User.create!(name: "Audit Outsider")
outsider.pseudonyms.create!(account: root, unique_id: "audit_outsider_#{run_id}@example.com")

deleted_user = User.create!(name: "Audit Deleted User")
deleted_user.pseudonyms.create!(account: root, unique_id: "audit_deleted_#{run_id}@example.com")
deleted_user.destroy!

deleted_pseudonym = student2.pseudonyms.create!(account: root, unique_id: "audit_deleted_p_#{run_id}@example.com")
deleted_pseudonym.destroy!

# Courses
course = root.courses.create!(name: "Audit Course Main", sis_source_id: "audit_sis_course")
course.offer!
course.enable_feature!(:final_grades_override)
course.update!(allow_final_grade_override: true)

sec1 = course.course_sections.create!(name: "Section 1")
sec2 = course.course_sections.create!(name: "Section 2")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec1)
course.enroll_user(ta_limited, "TaEnrollment", enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)
s1_enr = course.enroll_user(student1, "StudentEnrollment", enrollment_state: "active", section: sec1)
s2_enr = course.enroll_user(student2, "StudentEnrollment", enrollment_state: "active", section: sec2)

course_no_override = sub_account.courses.create!(name: "Audit Course No Override")
course_no_override.offer!
course_no_override.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
s1_no_ov_enr = course_no_override.enroll_user(student1, "StudentEnrollment", enrollment_state: "active")

course_empty = root.courses.create!(name: "Audit Course Empty")
course_empty.offer!
course_empty.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course_empty.enroll_user(student1, "StudentEnrollment", enrollment_state: "active")

deleted_course = root.courses.create!(name: "Audit Course Deleted")
deleted_course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
deleted_course.destroy!

copied_course = root.courses.create!(name: "Audit Course Copy")
copied_course.offer!

# Page views
t_now = Time.utc(2026, 11, 23, 18, 0, 0)
t_mid = Time.utc(2026, 11, 23, 12, 0, 0)
t_old = Time.utc(2026, 11, 22, 18, 0, 0)

req_pv1 = SecureRandom.uuid
pv1 = PageView.new(
  request_id: req_pv1,
  user: student1,
  account: root,
  url: "http://www.example.com/login?password=secret&foo=bar",
  controller: "login/canvas",
  action: "create",
  http_method: "post",
  remote_ip: "10.0.0.1",
  interaction_seconds: 5.0,
  user_request: true,
  participated: false,
  developer_key_id: DeveloperKey.default.id,
  created_at: t_now,
  updated_at: t_now
)
pv1.save!

# 1. Authentication audit records (including identical timestamps for [ts, id] bookmarking)
[
  [p1, "login", t_old, SecureRandom.uuid],
  [p1, "logout", t_now, req_pv1],
  [p1, "login", t_now, SecureRandom.uuid],
  [p1, "logout", t_now, SecureRandom.uuid],
  [p1_other, "login", t_mid, SecureRandom.uuid]
].each do |ps, etype, ts, rid|
  rec = Auditors::Authentication::Record.new(
    "id" => SecureRandom.uuid,
    "created_at" => ts,
    "pseudonym" => ps,
    "event_type" => etype,
    "request_id" => rid
  )
  Auditors::Authentication::Stream.insert(rec)
end

# 2. Course audit records (updated, created, concluded, copied_from, copied_to, reset_from, reset_to)
[
  [course, teacher, "created", { "name" => [nil, course.name], "created_source" => "manual" }, "manual", t_old, SecureRandom.uuid],
  [course, teacher, "updated", { "name" => ["Old", course.name] }, "api", t_now, req_pv1],
  [course, teacher, "concluded", {}, "manual", t_now, SecureRandom.uuid],
  [course, teacher, "copied_to", { "copied_to" => copied_course.id }, "manual", t_now, SecureRandom.uuid],
  [copied_course, teacher, "copied_from", { "copied_from" => course.id }, "manual", t_now, SecureRandom.uuid],
  [course_no_override, teacher, "updated", { "name" => ["A", "B"] }, "sis", t_mid, SecureRandom.uuid],
  [deleted_course, teacher, "deleted", {}, "manual", t_mid, SecureRandom.uuid]
].each do |c, u, etype, data, src, ts, rid|
  rec = Auditors::Course::Record.new(
    "id" => SecureRandom.uuid,
    "created_at" => ts,
    "course" => c,
    "user" => u,
    "event_type" => etype,
    "event_data" => data,
    "event_source" => src,
    "request_id" => rid
  )
  Auditors::Course::Stream.insert(rec)
end

# 3. Grade change audit records
# 3a. Override-only events on `course` and `course_no_override`
score1 = s1_enr.scores.find_by(course_score: true) || s1_enr.scores.create!(course_score: true, workflow_state: "active")
score1.update!(override_score: 92.5)
ov1 = Auditors::GradeChange::OverrideGradeChange.new(teacher, nil, nil, score1)
rec_ov1 = Auditors::GradeChange::Record.new(
  "id" => SecureRandom.uuid,
  "created_at" => t_now,
  "override_grade_change" => ov1,
  "event_type" => "grade_change",
  "request_id" => req_pv1
)
Auditors::GradeChange::Stream.insert(rec_ov1)

score2 = s2_enr.scores.find_by(course_score: true) || s2_enr.scores.create!(course_score: true, workflow_state: "active")
score2.update!(override_score: 88.0)
ov2 = Auditors::GradeChange::OverrideGradeChange.new(teacher, nil, 80.0, score2)
rec_ov2 = Auditors::GradeChange::Record.new(
  "id" => SecureRandom.uuid,
  "created_at" => t_now,
  "override_grade_change" => ov2,
  "event_type" => "grade_change",
  "request_id" => SecureRandom.uuid
)
Auditors::GradeChange::Stream.insert(rec_ov2)

# Override on course_no_override (should be filtered out by FilterProxy!)
score_no_ov = s1_no_ov_enr.scores.find_by(course_score: true) || s1_no_ov_enr.scores.create!(course_score: true, workflow_state: "active")
score_no_ov.update!(override_score: 95.0)
ov_hidden = Auditors::GradeChange::OverrideGradeChange.new(teacher, nil, nil, score_no_ov)
rec_ov_hidden = Auditors::GradeChange::Record.new(
  "id" => SecureRandom.uuid,
  "created_at" => t_now,
  "override_grade_change" => ov_hidden,
  "event_type" => "grade_change",
  "request_id" => SecureRandom.uuid
)
Auditors::GradeChange::Stream.insert(rec_ov_hidden)

# 3b. Assignment-backed grade change event on `course` (for testing fallback + anon/muted + normal queries)
asgn = course.assignments.create!(title: "Audit Assignment", points_possible: 10)
sub = asgn.grade_student(student1, grade: 8, grader: teacher).first
rec_asgn = Auditors::GradeChange::Record.new(
  "id" => SecureRandom.uuid,
  "created_at" => t_old,
  "submission" => sub,
  "event_type" => "grade_change",
  "request_id" => SecureRandom.uuid
)
Auditors::GradeChange::Stream.insert(rec_asgn)

anon_asgn = course.assignments.create!(title: "Anon Muted Assignment", points_possible: 10, anonymous_grading: true, muted: true)
anon_sub = anon_asgn.grade_student(student1, grade: 9, grader: teacher).first
rec_anon = Auditors::GradeChange::Record.new(
  "id" => SecureRandom.uuid,
  "created_at" => t_old,
  "submission" => anon_sub,
  "event_type" => "grade_change",
  "request_id" => SecureRandom.uuid
)
Auditors::GradeChange::Stream.insert(rec_anon)

empty_asgn = course_empty.assignments.create!(title: "Empty Assignment", points_possible: 10)
deleted_asgn = course.assignments.create!(title: "Deleted Assignment", points_possible: 10)
deleted_asgn.destroy!

out = {
  tokens: {
    site_admin: token_for(sa_user, site_admin),
    admin: token_for(admin_user, root),
    stats_admin: token_for(stats_user, root),
    other_admin: token_for(other_admin, other_root),
    teacher: token_for(teacher, root),
    ta_limited: token_for(ta_limited, root),
    student1: token_for(student1, root),
    outsider: token_for(outsider, root)
  },
  ids: {
    root: root.id,
    sub_account: sub_account.id,
    other_root: other_root.id,
    deleted_root: deleted_root.id,
    site_admin: site_admin.id,
    student1: student1.id,
    student2: student2.id,
    teacher: teacher.id,
    deleted_user: deleted_user.id,
    p1: p1.id,
    p1_other: p1_other.id,
    deleted_pseudonym: deleted_pseudonym.id,
    course: course.id,
    course_no_override: course_no_override.id,
    course_empty: course_empty.id,
    deleted_course: deleted_course.id,
    copied_course: copied_course.id,
    asgn: asgn.id,
    anon_asgn: anon_asgn.id,
    empty_asgn: empty_asgn.id,
    deleted_asgn: deleted_asgn.id
  },
  times: {
    start_after_old: Time.utc(2026, 11, 23, 0, 0, 0).iso8601,
    end_before_now: Time.utc(2026, 11, 23, 15, 0, 0).iso8601,
    future: Time.utc(2026, 11, 24, 0, 0, 0).iso8601
  }
}
puts JSON.generate(out)
