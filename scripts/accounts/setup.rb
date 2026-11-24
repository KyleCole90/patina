# frozen_string_literal: true
# Seeds an accounts test world in the current DB (slot 6) and prints JSON
# with tokens and IDs for rust/scripts/accounts/http_diff.py.

require "json"

now = Time.utc(2026, 11, 24, 12, 0, 0)
root = Account.default
root.name = "Default Account"
root.save!
Account.site_admin

sub1 = root.sub_accounts.create!(name: "Arts & Sciences", root_account: root, sis_source_id: "sub-arts")
sub2 = root.sub_accounts.create!(name: "Engineering", root_account: root, sis_source_id: "sub-eng")
sub_nested = sub1.sub_accounts.create!(name: "History Dept", root_account: root)

def make_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "accounts_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

admin, admin_tok = make_user(root, "Root Admin", "root_admin@example.com")
root.account_users.create!(user: admin)

sub_admin, sub_admin_tok = make_user(root, "Sub Admin", "sub_admin@example.com")
sub1.account_users.create!(user: sub_admin)

teacher, teacher_tok = make_user(root, "Regular Teacher", "teacher@example.com")
student, student_tok = make_user(root, "Regular Student", "student@example.com")
outsider, outsider_tok = make_user(root, "Outsider User", "outsider@example.com")

[admin, sub_admin, teacher, student, outsider].each do |u|
  UserAccountAssociation.find_or_create_by!(user_id: u.id, account_id: root.id) do |a|
    a.depth = 0
    a.root_account = root
  end
end

term = root.enrollment_terms.create!(name: "Fall 2026", sis_source_id: "term-f26")

c1 = Course.create!(name: "World History 101", course_code: "HIST101", account: sub1, enrollment_term: term, workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")

c2 = Course.create!(name: "Calculus I", course_code: "MATH101", account: sub2, enrollment_term: term, workflow_state: "created")
c2.enroll_teacher(teacher, enrollment_state: "active")

custom_role = root.roles.create!(name: "Department Reviewer", base_role_type: "AccountMembership")
RoleOverride.manage_role_override(root, custom_role, "read_course_list", enabled: true, locked: false)

notif_all = AccountNotification.create!(
  account: root,
  user: admin,
  subject: "Campus Maintenance",
  message: "Scheduled maintenance tonight",
  icon: "warning",
  start_at: now - 2.days,
  end_at: now + 7.days
)
notif_student = AccountNotification.create!(
  account: root,
  user: admin,
  subject: "Student Registration",
  message: "Register for spring classes",
  icon: "information",
  start_at: now - 1.day,
  end_at: now + 7.days
)
notif_student.account_notification_roles.create!(role: Role.get_built_in_role("StudentEnrollment", root_account_id: root.id))

brand_cfg = BrandConfig.create!(variables: { "ic-brand-primary" => "#123456" })
sbc = root.shared_brand_configs.create!(name: "Campus Blue", brand_config_md5: brand_cfg.md5)

report = root.account_reports.create!(
  user: admin,
  report_type: "provisioning_csv",
  workflow_state: "complete",
  progress: 100,
  parameters: { "courses" => true },
  start_at: now - 10.minutes,
  end_at: now - 9.minutes
)

puts JSON.generate({
  root_id: root.id,
  sub1_id: sub1.id,
  sub2_id: sub2.id,
  sub_nested_id: sub_nested.id,
  course1_id: c1.id,
  course2_id: c2.id,
  term_id: term.id,
  custom_role_id: custom_role.id,
  notif_all_id: notif_all.id,
  notif_student_id: notif_student.id,
  brand_config_md5: brand_cfg.md5,
  sbc_id: sbc.id,
  report_id: report.id,
  users: {
    admin: { id: admin.id, token: admin_tok },
    sub_admin: { id: sub_admin.id, token: sub_admin_tok },
    teacher: { id: teacher.id, token: teacher_tok },
    student: { id: student.id, token: student_tok },
    outsider: { id: outsider.id, token: outsider_tok }
  }
})
