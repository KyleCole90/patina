# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w25-courses-home gate 1. Prints one JSON line of ids.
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

def make_user(root, name, sis: nil)
  u = User.create!(name:, workflow_state: "registered")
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

admin, admin_p = make_user(root, "Admin One", sis: "sis_admin")
root.account_users.create!(user: admin)
sa, sa_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: sa)
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
student2, student2_p = make_user(root, "Student Two", sis: "sis_s2")
outsider, outsider_p = make_user(root, "Out Sider")

root.enable_feature!(:nav_menu_links)
sub = root.sub_accounts.create!(name: "Sub")
# Turnitin on the sub account (`Course#turnitin_enabled?`)
sub.turnitin_account_id = "12345"
sub.turnitin_shared_secret = "sekret"
sub.settings[:enable_turnitin] = true
sub.save!

course = sub.courses.create!(name: "Course One", workflow_state: "available", turnitin_comments: "be <honest>")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
l1 = NavMenuLink.create!(context: course, course_nav: true, url: "https://example.org/one", label: "Link One")
l2 = NavMenuLink.create!(context: course, course_nav: true, url: "/courses/#{course.id}/pages", label: "Link Two")
l3 = NavMenuLink.create!(context: sub, course_nav: true, url: "https://example.org/sub", label: "Sub Link")
NavMenuLink.create!(context: root, account_nav: true, user_nav: true, course_nav: false, url: "https://example.org/acct", label: "Acct Link")
NavMenuLink.create!(context: root, user_nav: true, url: "/profile", label: "User Link")
course.update!(tab_configuration: [{ id: 0 }, { id: "nav_menu_link_#{l2.id}", hidden: true }, { id: 11 }])
group = course.groups.create!(name: "Group One")
group.add_user(student)

tool = course.context_external_tools.create!(
  name: "Banks", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { course_navigation: { text: "Item Banks", url: "http://example.com/banks" } }
)
hidden_tool = course.context_external_tools.create!(
  name: "Hidden", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { course_navigation: { text: "Hidden Tool", url: "http://example.com/h", default: "disabled" } }
)

k6 = root.courses.create!(name: "K6 Course", workflow_state: "available")
k6.enable_feature!(:canvas_k6_theme)
k6.enroll_teacher(teacher, enrollment_state: "active")
k6.enroll_student(student, enrollment_state: "active")

nq = root.courses.create!(name: "NQ Course", workflow_state: "available")
nq.enable_feature!(:new_quizzes_native_experience)
nq.enroll_teacher(teacher, enrollment_state: "active")
nq.enroll_student(student, enrollment_state: "active")
nq.context_external_tools.create!(
  name: "Banks", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { course_navigation: { text: "Item Banks", url: "http://example.com/banks" } }
)

k5_acct = root.sub_accounts.create!(name: "K5")
k5_acct.settings[:enable_as_k5_account] = { value: true }
k5_acct.save!
k5 = k5_acct.courses.create!(name: "K5 Subject", workflow_state: "available")
k5.enroll_teacher(teacher, enrollment_state: "active")
k5.enroll_student(student, enrollment_state: "active")
k5_link = NavMenuLink.create!(context: k5, course_nav: true, url: "https://example.org/k5", label: "K5 Link")
k5_tool = k5.context_external_tools.create!(
  name: "K5 Tool", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { course_navigation: { text: "K5 Tool", url: "http://example.com/k5" } }
)
k5.context_external_tools.create!(
  name: "K5 Off", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { course_navigation: { text: "K5 Off", url: "http://example.com/k5off", default: "disabled" } }
)
k5.update!(tab_configuration: [{ id: "context_external_tool_#{k5_tool.id}", hidden: true }, { id: "nav_menu_link_#{k5_link.id}", hidden: true }])
home = k5_acct.courses.create!(name: "Homeroom", workflow_state: "available", homeroom_course: true)
home.enroll_teacher(teacher, enrollment_state: "active")
home.enroll_student(student, enrollment_state: "active")

hz_acct = root.sub_accounts.create!(name: "Horizon")
hz_acct.enable_feature!(:horizon_course_setting)
hz = hz_acct.courses.create!(name: "Horizon Course", workflow_state: "available", horizon_course: true)
hz.enroll_teacher(teacher, enrollment_state: "active")

other_root = Account.create!(name: "Other Root")
other_root.account_users.create!(user: sa)

# global announcement (courses#show and settings render none)
AccountNotification.create!(account: root, user: admin, subject: "Heads up", message: "<p>Hello</p>",
                            start_at: 1.day.ago, end_at: 1.day.from_now)

# logins for the roster page: SSO, another root, MFA
cas = root.authentication_providers.create!(auth_type: "cas", auth_base: "http://cas.example.com")
student2.pseudonyms.create!(account: root, unique_id: "s2-sso", authentication_provider: cas)
student2.pseudonyms.create!(account: other_root, unique_id: "s2-other", password: "password123", password_confirmation: "password123")
require "rotp"
student2.otp_secret_key = ROTP::Base32.random
student2.save!
root.enable_feature!(:course_admin_role_masquerade_permission_check)


# 401 variants on courses#show: claimed, not started yet
unpub = root.courses.create!(name: "Unpub", workflow_state: "claimed")
unpub.enroll_student(student, enrollment_state: "active")
future = root.courses.create!(name: "Future", workflow_state: "available", start_at: 10.days.from_now,
                              conclude_at: 30.days.from_now, restrict_enrollments_to_course_dates: true,
                              restrict_student_future_view: true)
fe = future.enroll_student(student, enrollment_state: "active")
fe.enrollment_state.update_columns(state: "pending_active", state_valid_until: 10.days.from_now, state_is_current: true)
# invitation reject, self unenrollment
inv_course = root.courses.create!(name: "Invited", workflow_state: "available")
inv = inv_course.enroll_student(outsider)
se_course = root.courses.create!(name: "Self Enrolled", workflow_state: "available")
se = se_course.enroll_student(outsider, enrollment_state: "active")
se.update_columns(self_enrolled: true)
# needs grading counts
asg = course.assignments.create!(title: "Graded", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
asg.submit_homework(student, body: "hi")
mod = course.assignments.create!(title: "Moderated", submission_types: "online_text_entry", points_possible: 10,
                                 moderated_grading: true, grader_count: 1, final_grader: teacher, workflow_state: "published")
mod.submit_homework(student2, body: "yo")
# avatars on the roster page
root.settings[:avatars] = "enabled"
root.save!
student2.update!(avatar_image_url: "https://example.com/a.png", avatar_image_source: "external", avatar_state: "approved")

# recent messages on the roster user pages
t1 = course.discussion_topics.create!(title: "Talk <one>", message: "hi", user: teacher, workflow_state: "active")
t1.discussion_entries.create!(message: "<p>first from s2</p>", user: student2)
t1.discussion_entries.create!(message: "<p>second from s2</p>", user: student2).update_columns(created_at: 1.minute.from_now)
locked = course.discussion_topics.create!(title: "Locked", message: "x", user: teacher, workflow_state: "active",
                                          unlock_at: 2.days.from_now)
locked.discussion_entries.create!(message: "<p>locked entry</p>", user: student2)
group.add_user(student2)
gt = group.discussion_topics.create!(title: "Group talk", message: "g", user: student)
gt.discussion_entries.create!(message: "<p>group entry</p>", user: student2)

# a student_context_card tool that isn't admin-analytics: no custom links
course.context_external_tools.create!(
  name: "Card Tool", consumer_key: "k", shared_secret: "s", domain: "example.com",
  settings: { student_context_card: { url: "http://example.com/card", text: "Card" } }
)

# update_settings turning paces off with Course Pacing overrides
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

puts({
  root: root.id, sub: sub.id, site_admin: site_admin.id, other_root: other_root.id,
  admin_p: admin_p.id, sa_p: sa_p.id, teacher_p: teacher_p.id, student_p: student_p.id,
  student2_p: student2_p.id, outsider_p: outsider_p.id,
  student: student.id, student2: student2.id, teacher: teacher.id,
  course: course.id, k6: k6.id, nq: nq.id, k5: k5.id, home: home.id, hz: hz.id,
  unpub: unpub.id, future: future.id, inv_course: inv_course.id, inv_uuid: inv.uuid,
  se_course: se_course.id, se_uuid: se.uuid, outsider: outsider.id,
  pc: pc.id, pasg: pasg.id,
  group: group.id, l1: l1.id, l2: l2.id, l3: l3.id, tool: tool.id, hidden_tool: hidden_tool.id,
}.to_json)
