# frozen_string_literal: true

# Gate 1 seed for wave 22 users (CASESET picks the extra rows).
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
Time.zone = "UTC"
now = Time.zone.parse("2026-12-01T12:00:00Z")
Timecop.freeze(now) do
  root = Account.default(force_create: true)
  sa = Account.site_admin(force_create: true)
  root.update!(name: "Default Account", default_time_zone: "UTC")
  root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?

  mkuser = lambda do |name, acct = root, state: "registered"|
    u = User.create!(name:, workflow_state: state)
    p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
    u.communication_channels.create!(path: "#{name.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    [u, p]
  end

  s1, s1_p = mkuser.call("Sam")
  s2, s2_p = mkuser.call("Sue")
  admin, admin_p = mkuser.call("Admin")
  root.account_users.create!(user: admin)
  extra = {}

  case ENV["CASESET"]
  when "a"
    # unregistered user (registration_incomplete), notification categories,
    # a non-English user, an account notification, odd preferences
    pre, pre_p = mkuser.call("Pre", state: "pre_registered")
    Notification.create!(name: "Assignment Due Date Changed", category: "Due Date")
    Notification.create!(name: "Grade Weight Changed", category: "Grading")
    root.settings[:allow_sending_scores_in_emails] = true
    root.save!
    s2.update!(locale: "es")
    s2.preferences[:send_scores_in_emails] = 1
    s2.preferences[:read_notification_privacy_info] = { a: [1, 2.5, nil] }
    s2.save!
    AccountNotification.create!(account: root, subject: "Heads up", message: "<p>Hi {{CANVAS_USER_ID}}</p>", icon: "information",
                                start_at: now - 2.days, end_at: now + 2.days, user: admin)
    AccountNotification.create!(account: root, subject: "Old one", message: "<p>Past</p>", icon: "error",
                                start_at: now - 9.days, end_at: now - 5.days, user: admin)
    sis_u, sis_p = mkuser.call("Sisy")
    sis_p.update!(sis_user_id: "sis-1")
    c = root.courses.create!(name: "Main", workflow_state: "available")
    c.enroll_teacher(admin, enrollment_state: "active")
    c.enroll_student(sis_u, enrollment_state: "active")
    vd, vd_p = mkuser.call("Vandy")
    vd.update!(name: "Ann Van Dyke", sortable_name: "Van Dyke, Ann")
    s1.update_columns(stuck_sis_fields: "name,short_name")
    obs, obs_p = mkuser.call("Obs")
    UserObservationLink.create!(student: sis_u, observer: obs, root_account: root, workflow_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { pre: pre.id, pre_p: pre_p.id, pre_cc: pre.communication_channels.first.id, s1_cc: s1.communication_channels.first.id,
              sis_u: sis_u.id, sis_p: sis_p.id, c: c.id, obs: obs.id, obs_p: obs_p.id, vd: vd.id, vd_p: vd_p.id }
  when "ul"
    # user lists: logins, SIS ids, shared and unconfirmed emails, SMS, a
    # teacher (closed), an admin (preferred), a site admin login (trusted)
    c = root.courses.create!(name: "Main", workflow_state: "available")
    t, t_p = mkuser.call("Teach")
    c.enroll_teacher(t, enrollment_state: "active")
    sub = root.sub_accounts.create!(name: "Sub")
    sub_admin, sub_admin_p = mkuser.call("SubAdm")
    sub.account_users.create!(user: sub_admin)
    sis_u, sis_p = mkuser.call("Sisy")
    sis_p.update!(sis_user_id: "SIS-1", integration_id: "INT-1")
    sis_u.pseudonyms.create!(account: root, unique_id: "sisy2", password: "password123", password_confirmation: "password123")
    a1, = mkuser.call("Ann")
    a2, = mkuser.call("Bob")
    a1.communication_channels.create!(path: "shared@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    a2.communication_channels.create!(path: "Shared@Example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    a2.communication_channels.create!(path: "pending@example.com", path_type: "email") { |cc| cc.workflow_state = "unconfirmed" }
    smsu, = mkuser.call("Texty")
    smsu.communication_channels.create!(path: "8015551234@txt.att.net", path_type: "sms") { |cc| cc.workflow_state = "active" }
    sau, sau_p = mkuser.call("Sauser", sa)
    sau.pseudonyms.create!(account: root, unique_id: "sauser-root", password: "password123", password_confirmation: "password123")
    sa.account_users.create!(user: sau)
    salone, = mkuser.call("Saonly", sa)
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, t: t.id, t_p: t_p.id, sub: sub.id, sub_admin_p: sub_admin_p.id, sau_p: sau_p.id, salone: salone.id }
  when "ulopen"
    root.settings[:open_registration] = true
    root.save!
    c = root.courses.create!(name: "Main", workflow_state: "available")
    t, t_p = mkuser.call("Teach")
    c.enroll_teacher(t, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, t_p: t_p.id }
  end

  puts JSON.generate({ **extra, root: root.id, sa: sa.id, s1: s1.id, s1_p: s1_p.id, s2: s2.id, s2_p: s2_p.id, admin: admin.id, admin_p: admin_p.id })
end
