# frozen_string_literal: true
# Seeds slot 13's DB with accounts, courses, sections, terms, overrides,
# enrollments, roles, and temporary enrollment pairings for Gate 1 HTTP parity.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
EnrollmentTerm.ensure_dummy_enrollment_term
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.update!(name: "Root")
sub = Account.create!(name: "SubAccount", parent_account: root)
sub.update!(sis_source_id: "SUB-SIS")

admin = User.create!(name: "Admin User")
admin.pseudonyms.create!(unique_id: "admin@example.com", password: "password", password_confirmation: "password", account: root, sis_user_id: "SIS-ADMIN")
admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
root.account_users.create!(user: admin, role: admin_role)

sub_admin = User.create!(name: "Sub Admin")
sub_admin.pseudonyms.create!(unique_id: "subadmin@example.com", password: "password", password_confirmation: "password", account: root)
sub.account_users.create!(user: sub_admin, role: admin_role)

teacher = User.create!(name: "Teacher One")
teacher.pseudonyms.create!(unique_id: "teacher@example.com", password: "password", password_confirmation: "password", account: root, sis_user_id: "SIS-TEACHER")

student1 = User.create!(name: "Alice Student")
student1.pseudonyms.create!(unique_id: "alice@example.com", password: "password", password_confirmation: "password", account: root, sis_user_id: "SIS-ALICE")

student2 = User.create!(name: "Bob Student")
student2.pseudonyms.create!(unique_id: "bob@example.com", password: "password", password_confirmation: "password", account: root, sis_user_id: "SIS-BOB")

outsider = User.create!(name: "Outsider User")
outsider.pseudonyms.create!(unique_id: "outsider@example.com", password: "password", password_confirmation: "password", account: root, sis_user_id: "SIS-OUT")

observer = User.create!(name: "Observer User")
observer.pseudonyms.create!(unique_id: "observer@example.com", password: "password", password_confirmation: "password", account: root)

foreign = User.create!(name: "Foreign User")

# Terms
default_term = root.default_enrollment_term
term1 = root.enrollment_terms.create!(name: "Fall 2026", sis_source_id: "FALL26", start_at: Time.utc(2026, 9, 1), end_at: Time.utc(2026, 12, 20))
term1.set_overrides(root, "StudentEnrollment" => { start_at: Time.utc(2026, 9, 5).iso8601, end_at: Time.utc(2026, 12, 15).iso8601 })
term2 = root.enrollment_terms.create!(name: "Spring 2027", start_at: Time.utc(2027, 1, 10), end_at: Time.utc(2027, 5, 20))
term_del = root.enrollment_terms.create!(name: "Old Term")
term_del.destroy

# Custom role
custom_role = root.roles.create!(name: "CustomTA", base_role_type: "TaEnrollment")
inactive_role = root.roles.create!(name: "InactiveRole", base_role_type: "TeacherEnrollment")
inactive_role.deactivate

# Courses & sections
course1 = root.courses.create!(name: "Math 101", sis_source_id: "MATH101", integration_id: "INT-MATH", workflow_state: "available", enrollment_term: term1)
sec1a = course1.default_section
sec1a.update!(name: "Section Alpha", sis_source_id: "SEC-A", integration_id: "INT-A")
sec1b = course1.course_sections.create!(name: "Section Beta", sis_source_id: "SEC-B")
sec_empty = course1.course_sections.create!(name: "Empty Section")

course2 = sub.courses.create!(name: "History 201", sis_source_id: "HIST201", workflow_state: "available", enrollment_term: term2)
sec2 = course2.default_section
sec2.update!(name: "History Default")

course3 = root.courses.create!(name: "Physics 301", sis_source_id: "PHYS301", workflow_state: "available", enrollment_term: term1)

course_concluded = root.courses.create!(name: "Concluded Course", workflow_state: "completed")

# Enrollments
e_teacher = course1.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec1a)
e_s1 = course1.enroll_user(student1, "StudentEnrollment", enrollment_state: "active", section: sec1a)
e_s2 = course1.enroll_user(student2, "StudentEnrollment", enrollment_state: "invited", section: sec1b)
e_obs = course1.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1a, associated_user_id: student1.id)
e_inactive = course2.enroll_user(student1, "StudentEnrollment", enrollment_state: "inactive", section: sec2)
e_teacher2 = course2.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec2)

# Group membership for include[]=group_ids parity
grp1 = course1.groups.create!(name: "Study Group 1")
grp1.add_user(student1)

# Pairing (enable temp enrollments flag for pairing reads, then we'll test both)
root.enable_feature!(:temporary_enrollments)
pairing = TemporaryEnrollmentPairing.create!(root_account: root, created_by: admin, ending_enrollment_state: "completed")

# Final grade override + grading period + temporary enrollment + self-enrollment + default-section course
root.enable_feature!(:final_grades_override)
gpg = root.grading_period_groups.create!(title: "GP Group")
gpg.enrollment_terms << term1
gp1 = gpg.grading_periods.create!(title: "Period 1", start_date: Time.utc(2026, 9, 1), end_date: Time.utc(2026, 11, 1), close_date: Time.utc(2026, 11, 5))

course_ovr = root.courses.create!(name: "Override 401", workflow_state: "available", enrollment_term: term1)
course_ovr.enable_feature!(:final_grades_override)
course_ovr.update!(allow_final_grade_override: true)
sec_ovr = course_ovr.default_section
course_ovr.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec_ovr)
e_ovr = course_ovr.enroll_user(student1, "StudentEnrollment", enrollment_state: "active", section: sec_ovr)
Score.where(enrollment: e_ovr, grading_period_id: nil).first_or_create!(course_score: true).update!(current_score: 88.0, final_score: 88.0, override_score: 95.0)
Score.create!(enrollment: e_ovr, grading_period: gp1, current_score: 91.0, final_score: 91.0)

e_temp = course3.enroll_user(
  student2,
  "TeacherEnrollment",
  enrollment_state: "active",
  temporary_enrollment_source_user_id: teacher.id,
  temporary_enrollment_pairing_id: pairing.id
)

root.allow_self_enrollment!
course_self = root.courses.create!(name: "Self Enroll 101", workflow_state: "available", open_enrollment: true)
course_self.update_attribute(:self_enrollment, true)
course_self.default_section

course_nosec = root.courses.create!(name: "No Section 101", workflow_state: "available")
course_nosec.course_sections.each(&:destroy)

# Tokens & pseudonyms
tokens = {}
pseudonyms = {}
{
  admin: admin,
  sub_admin: sub_admin,
  teacher: teacher,
  student1: student1,
  student2: student2,
  observer: observer,
  outsider: outsider,
}.each do |k, u|
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "parity")
  tokens[k] = t.full_token
  pseudonyms[k] = u.pseudonyms.first&.id
end

puts({
  root_id: root.id,
  sub_id: sub.id,
  admin_id: admin.id,
  teacher_id: teacher.id,
  student1_id: student1.id,
  student2_id: student2.id,
  observer_id: observer.id,
  outsider_id: outsider.id,
  foreign_id: foreign.id,
  default_term_id: default_term.id,
  term1_id: term1.id,
  term2_id: term2.id,
  term_del_id: term_del.id,
  custom_role_id: custom_role.id,
  inactive_role_id: inactive_role.id,
  course1_id: course1.id,
  course2_id: course2.id,
  course3_id: course3.id,
  course_concluded_id: course_concluded.id,
  sec1a_id: sec1a.id,
  sec1b_id: sec1b.id,
  sec_empty_id: sec_empty.id,
  sec2_id: sec2.id,
  e_teacher_id: e_teacher.id,
  e_s1_id: e_s1.id,
  e_s2_id: e_s2.id,
  e_obs_id: e_obs.id,
  e_inactive_id: e_inactive.id,
  e_teacher2_id: e_teacher2.id,
  pairing_id: pairing.id,
  gp1_id: gp1.id,
  course_ovr_id: course_ovr.id,
  e_ovr_id: e_ovr.id,
  e_temp_id: e_temp.id,
  course_self_id: course_self.id,
  self_enrollment_code: course_self.self_enrollment_code,
  course_nosec_id: course_nosec.id,
  tokens: tokens,
  pseudonyms: pseudonyms,
}.to_json)
