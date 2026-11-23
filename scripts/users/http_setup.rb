# frozen_string_literal: true

# Seeds a clean world in slot SLOT's test DB for Gate 1 HTTP parity of route group `users`.
require "json"

require Rails.root.join("spec/support/test_database_utils").to_s

# Wipe only non-empty tables cleanly with DELETE (avoids slow TRUNCATE fsyncs)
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

Account.site_admin
default_acc = Account.default
default_acc.settings[:enable_profiles] = true
default_acc.settings[:admins_can_view_notifications] = true
default_acc.settings[:can_add_pronouns] = true
default_acc.settings[:pronouns] = %w[She/Her He/Him They/Them]
default_acc.save!
default_acc.enable_canvas_authentication
default_acc.enable_self_registration

def mk_user(name:, email:, account:, role_admin: false, site_admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.workflow_state = "registered"
  u.save!
  p = u.pseudonyms.create!(account: account, unique_id: email, password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  u.update_account_associations
  if role_admin
    account.account_users.create!(user: u)
  end
  if site_admin
    Account.site_admin.account_users.create!(user: u)
  end
  tok = u.access_tokens.create!(purpose: "test")
  [u, p, cc, tok.full_token]
end

site_admin, sa_p, _, sa_tok = mk_user(name: "Site Admin", email: "siteadmin@example.com", account: Account.site_admin, site_admin: true)
default_acc.account_users.create!(user: site_admin)
admin, admin_p, _, admin_tok = mk_user(name: "Account Admin", email: "admin@example.com", account: default_acc, role_admin: true)
teacher, teacher_p, _, teacher_tok = mk_user(name: "Alice Teacher", email: "teacher@example.com", account: default_acc)
student, student_p, student_cc, student_tok = mk_user(name: "Bob Student", email: "student@example.com", account: default_acc)
student2, student2_p, _, student2_tok = mk_user(name: "Carol Student", email: "student2@example.com", account: default_acc)
observer, observer_p, _, observer_tok = mk_user(name: "Dave Observer", email: "observer@example.com", account: default_acc)
outsider, outsider_p, _, outsider_tok = mk_user(name: "Eve Outsider", email: "outsider@example.com", account: default_acc)

# Profile details on student
student.profile.update!(title: "Sophomore", bio: "Loves math")
student.profile.links.create!(url: "https://example.org", title: "Portfolio")

# Courses & enrollments
course = default_acc.courses.create!(name: "Biology 101", course_code: "BIO101", workflow_state: "available")
course2 = default_acc.courses.create!(name: "Chemistry 201", course_code: "CHEM201", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
se = course.enroll_student(student, enrollment_state: "active")
se2 = course2.enroll_student(student2, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
course2.enroll_teacher(teacher, enrollment_state: "active")

# Score on student enrollment
se.scores.create!(course_score: true, current_score: 88.5, unposted_current_score: 91.0, workflow_state: "active")

# Pre-seed custom colors, settings, tutorial statuses on student
student.set_preference(:custom_colors, { course.asset_string => "#123456" })
student.set_preference(:new_user_tutorial_statuses, { "home" => true })
student.preferences[:manual_mark_as_read] = true
student.save!

# Pre-seed CustomData
cd = CustomData.create!(user: student, namespace: "com.example.app")
cd.set_data("profile/color", "blue")
cd.set_data("profile/level", "3")
cd.save!

# Pre-seed Messages
m1 = Message.create!(user: student, body: "site admin msg", subject: "Subj 1", root_account_id: Account.site_admin.id)
m2 = Message.create!(user: student, body: "account msg", subject: "Subj 2", root_account_id: default_acc.id)

# Pre-seed PageViews
PageView.create!(
  request_id: "pv-req-1",
  user: student,
  url: "http://www.example.com/courses/#{course.id}",
  context_id: course.id,
  context_type: "Course",
  controller: "courses",
  action: "show",
  account_id: default_acc.id,
  http_method: "GET",
  remote_ip: "127.0.0.1",
  user_request: true,
  participated: false,
  created_at: 10.minutes.ago
)

# Observation link (observer -> student)
UserObservationLink.create_or_restore(student: student, observer: observer, root_account: default_acc)

# Observer alert threshold + alert (Course context + AccountNotification context)
thresh = ObserverAlertThreshold.create!(
  observer: observer,
  student: student,
  alert_type: "course_grade_high",
  threshold: "90"
)
alert = ObserverAlert.create!(
  observer: observer,
  student: student,
  observer_alert_threshold: thresh,
  alert_type: "course_grade_high",
  context: course,
  workflow_state: "unread",
  action_date: Time.zone.now,
  title: "High grade in Biology 101"
)
an = AccountNotification.create!(
  account: default_acc,
  user: admin,
  subject: "Welcome",
  message: "Hello",
  start_at: 1.day.ago,
  end_at: 1.day.from_now
)
alert_an = ObserverAlert.create!(
  observer: observer,
  student: student,
  observer_alert_threshold: thresh,
  alert_type: "institution_announcement",
  context: an,
  workflow_state: "unread",
  action_date: Time.zone.now,
  title: "Institution announcement"
)

# Observer pairing code on student2
pairing = student2.generate_observer_pairing_code

# Notifications (reset sequence so ids stay 1, 2 across runs; Rails caches Notification.all_cached in-process)
ActiveRecord::Base.connection.execute("SELECT setval('public.notifications_id_seq', 1, false)")
Notification.create!(name: "New Announcement", category: "Announcements")
Notification.create!(name: "Course Started", category: "Registration")

puts({
  account_id: default_acc.id,
  site_admin_id: site_admin.id,
  admin_id: admin.id,
  teacher_id: teacher.id,
  student_id: student.id,
  student2_id: student2.id,
  observer_id: observer.id,
  outsider_id: outsider.id,
  site_admin_token: sa_tok,
  admin_token: admin_tok,
  teacher_token: teacher_tok,
  student_token: student_tok,
  student2_token: student2_tok,
  observer_token: observer_tok,
  outsider_token: outsider_tok,
  site_admin_pseudonym_id: sa_p.id,
  admin_pseudonym_id: admin_p.id,
  teacher_pseudonym_id: teacher_p.id,
  student_pseudonym_id: student_p.id,
  student2_pseudonym_id: student2_p.id,
  observer_pseudonym_id: observer_p.id,
  outsider_pseudonym_id: outsider_p.id,
  student_cc_id: student_cc.id,
  student_email: student_cc.path,
  student_uuid: student.uuid,
  student_avatar_key: User.avatar_key(student.id),
  course_id: course.id,
  course2_id: course2.id,
  student_enrollment_id: se.id,
  student2_enrollment_id: se2.id,
  message1_id: m1.id,
  message2_id: m2.id,
  threshold_id: thresh.id,
  alert_id: alert.id,
  alert_an_id: alert_an.id,
  pairing_code: pairing.code,
}.to_json)
