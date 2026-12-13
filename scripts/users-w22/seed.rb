# frozen_string_literal: true

# Gate 1 seed for users and profile (CASESET picks the extra rows).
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

  # Keep the registration notification present for every signup flow.
  # BroadcastPolicy can retain the finder across test server requests.
  if %w[forms pending signup].include?(ENV["CASESET"])
    Notification.create!(name: "Confirm Registration", category: "Registration")
  end

  case ENV["CASESET"]
  when "a", "sessions", "mail"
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
    if ENV["CASESET"] == "mail"
      cc = pre.communication_channels.first
      cc.update_columns(path: "not(a)@valid", workflow_state: "unconfirmed")
      extra[:invalid_code] = cc.confirmation_code
    end
    if ENV["CASESET"] == "sessions"
      vd.update_columns(features_used: "one,,one,three,,,", sortable_name: nil, preferences: nil,
                        reminder_time_for_due_dates: nil, reminder_time_for_grading: nil)
      s2.preferences[:read_notification_privacy_info] = { a: [1, 0.00001, 1.0e18, nil] }
      s2.save!
    end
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
  when "links", "linked"
    sa.account_users.create!(user: admin)
    Setting.set("dev_key_test_cluster_checks_enabled", "1") if ENV["CASESET"] == "linked"
    extra[:observer_auth] = AccessToken.create!(user: s2, developer_key: DeveloperKey.default, purpose: "observer").full_token
    %w[active cluster expired].each do |kind|
      key = DeveloperKey.create!(name: kind, workflow_state: "active", test_cluster_only: kind == "cluster")
      key.update!(auto_expire_tokens: false)
      access = AccessToken.create!(user: s1, developer_key: key)
      extra["#{kind}_access"] = access.full_token
      access.update_columns(permanent_expires_at: now - 1.day) if kind == "expired"
    end
    sub = root.sub_accounts.create!(name: "Dept")
    %w[active invited inactive].each_with_index do |state, i|
      course = sub.courses.create!(name: "Linked #{state}", workflow_state: "available")
      enrollment = course.enroll_student(s1, enrollment_state: state)
      if i.zero?
        enrollment.update!(start_at: now + 1.day, end_at: now + 3.weeks)
        observer = course.enroll_user(s2, "ObserverEnrollment", associated_user_id: s1.id, enrollment_state: "active")
        observer.destroy
      end
    end
    if ENV["CASESET"] == "linked"
      UserObservationLink.create!(student: s1, observer: s2, root_account: root, workflow_state: "active")
      digest = Authlogic::CryptoProviders::Sha512.encrypt("password123", s1_p.password_salt)
      s1_p.update_columns(crypted_password: digest)
    end
    EnrollmentState.find_each(&:ensure_current_state)
    UserPastLtiId.create!(user: s2, context: root, user_uuid: "previous-uuid", user_lti_id: "old-id", user_lti_context_id: "previous-lti")
    extra[:pairing_code] = s1.generate_observer_pairing_code.code
    s1.user_account_associations.where(account: sub).delete_all
  when "alerts", "orphan"
    c = root.courses.create!(name: "Alerts", workflow_state: "available")
    c.enroll_student(s1, enrollment_state: "active")
    UserObservationLink.create!(student: s1, observer: s2, root_account: root, workflow_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    threshold = ObserverAlertThreshold.create!(student: s1, observer: s2, alert_type: "course_announcement", workflow_state: "active")
    assignment = c.assignments.create!(name: "Paper", submission_types: "online_text_entry", workflow_state: "published")
    discussion = c.discussion_topics.create!(title: "Welcome", message: "Hello", user: admin, workflow_state: "active")
    submission = assignment.submit_homework(s1, submission_type: "online_text_entry", body: "Response")
    extra[:alerts] = [c, assignment, discussion, submission].to_h do |context|
      alert = ObserverAlert.create!(student: s1, observer: s2, observer_alert_threshold: threshold,
                                    title: "Announcement", alert_type: "course_announcement", action_date: now,
                                    workflow_state: "unread", context:)
      [context.class.name, alert.id]
    end
    if ENV["CASESET"] == "orphan"
      ObserverAlert.update_all(context_id: 999999)
    end
  when "noemail"
    [s1, s2].each do |user|
      user.update_columns(workflow_state: "pre_registered")
      user.communication_channels.delete_all
    end
    s2.communication_channels.create!(path: "test", path_type: "twitter")
  when "avatars"
    Setting.set("avatar_external_url_patterns", "^https://pictures[.]example[.]org/,^https://cdn[.]example[.]org/")
    folder = s1.profile_pics_folder
    4.times do |i|
      a = Attachment.create!(context: s1, folder:, filename: "sample#{i}.txt", uploaded_data: StringIO.new("data"))
      next if i.zero?

      a.update_columns(content_type: "image/png", display_name: "Avatar #{i}.png", filename: "sample#{i}.png")
      if i == 1
        a.update_columns(instfs_uuid: "attachment-image-1")
      elsif i == 2
        Thumbnail.insert_all!([{ parent_id: a.id, thumbnail: "thumb", content_type: "image/png",
                                 filename: "sample2_thumb.png", size: 4, created_at: now, updated_at: now }])
      end
    end
  when "reactivate"
    sa.account_users.create!(user: admin)
    s1_p.update!(sis_user_id: "reactivate")
    s1.remove_from_root_account(root)
  when "pending"
    root.canvas_authentication_provider.update!(self_registration: "all")
    mkuser.call("Waiting", state: "creation_pending")
    mkuser.call("Approval", state: "pending_approval")
  when "signup"
    root.settings[:self_enrollment] = "any"
    root.save!
    root.canvas_authentication_provider.update!(self_registration: "all")
    %w[open full ended].each do |name|
      c = root.courses.create!(name:, workflow_state: "available")
      c.update_columns(self_enrollment_code: name, self_enrollment: true,
                       self_enrollment_limit: name == "full" ? 0 : 3,
                       restrict_enrollments_to_course_dates: true, conclude_at: name == "ended" ? now - 1.day : now + 1.day)
      c.enroll_student(s1, enrollment_state: "active")
    end
    EnrollmentState.find_each(&:ensure_current_state)
    extra[:code] = s1.generate_observer_pairing_code.code
  when "notify"
    ["Confirm Registration", "Pseudonym Registration", "Pseudonym Registration Done", "Merge Email Communication Channel"].each do |name|
      Notification.create!(name:, category: "Registration")
    end
    root.enable_feature!(:self_service_user_merge)
    root.canvas_authentication_provider.update!(self_registration: "all")
  when "forms", "limited", "closed"
    other = Account.create!(name: "Remote")
    other.account_users.create!(user: admin)
    extra[:other] = other.id
    s1_p.update!(integration_id: "taken")
    root.disable_feature!(:login_registration_ui_identity)
    unless ENV["CASESET"] == "closed"
      provider = root.canvas_authentication_provider
      provider.self_registration = ENV["CASESET"] == "limited" ? "observer" : "all"
      provider.save!
    end
  when "pages"
    sa.account_users.create!(user: admin)
    44.times do |i|
      m = Message.create!(user: s1, subject: "Message <#{i}>", body: "Record #{i}", to: "sam@example.com",
                          workflow_state: "sent", path_type: "email", from_name: "Canvas", notification_name: "Test",
                          created_at: now - (i / 11).days - i.seconds)
      next unless i.zero?

      m.update_columns(context_type: "ErrorReport", from: "help@example.com", html_body: "<p>Value <%= 2 %></p>")
      extra[:report] = m.id
    end
    c = root.courses.create!(name: "Main", workflow_state: "available")
    c.enroll_teacher(admin, enrollment_state: "active")
    c.enroll_student(s1, enrollment_state: "active")
    section = c.course_sections.create!(name: "Second")
    c.enroll_student(s1, enrollment_state: "active", section:, allow_multiple_enrollments: true)
    c.enroll_user(s2, "ObserverEnrollment", associated_user_id: s1.id, enrollment_state: "active")
    3.times do |i|
      a = c.assignments.create!(name: "Paper #{i}", submission_types: "online_text_entry", workflow_state: "published")
      a.submit_homework(s1, submission_type: "online_text_entry", body: "Response #{i}")
    end
    EnrollmentState.find_each(&:ensure_current_state)
    extra[:c] = c.id
    extra[:group] = c.groups.create!(name: "Team").id
  when "confirm"
    ["Confirm Registration", "Confirm Email Communication Channel", "Confirm SMS Communication Channel"].each do |name|
      Notification.create!(name:, category: "Registration")
    end
    root.settings[:product_name] = "Canvas & Friends"
    root.save!
    s2.update!(locale: "es", short_name: "Sue & Co")
    ["s1", "s2"].zip([s1, s2]).each do |label, u|
      extra["#{label}_email"] = u.communication_channels.first.id
      %w[email sms slack].each do |type|
        path = type == "email" ? "test-#{label}@example.com" : "#{u.id}8015551234@txt.att.net"
        cc = u.communication_channels.create!(path:, path_type: type) { |channel| channel.workflow_state = "unconfirmed" }
        extra["#{label}_#{type}_pending"] = cc.id
      end
    end
    %w[retired missing create duplicate].each do |kind|
      cc = s1.communication_channels.create!(path: "#{kind}@example.com", path_type: "email") { |channel| channel.workflow_state = "active" }
      case kind
      when "retired" then cc.update_columns(workflow_state: "retired")
      when "missing" then cc.update_columns(confirmation_code: nil, workflow_state: "retired")
      when "create" then cc.update_columns(build_pseudonym_on_confirm: true)
      when "duplicate" then cc.update_columns(path: "SAM@example.com", path_type: "personal_email")
      end
      extra[kind] = cc.id
    end
    c = root.courses.create!(name: "Confirmation", workflow_state: "available")
    extra[:active] = c.enroll_student(s2, enrollment_state: "active").id
    extra[:invited] = c.enroll_student(s1, enrollment_state: "invited").id
    pending, = mkuser.call("NotRegistered", state: "pre_registered")
    extra[:preg] = pending.id
    extra[:pre_invited] = c.enroll_student(pending, enrollment_state: "invited").id
    EnrollmentState.find_each(&:ensure_current_state)
    Notification.create!(name: "Enrollment Invitation", category: "Invitation")
    Notification.create!(name: "Enrollment Registration", category: "Registration")
  when "observation_merges"
    sa.account_users.create!(user: admin)
    other, = mkuser.call("Other")
    dup, = mkuser.call("Duplicate")
    gone, = mkuser.call("Retired")
    [[s1, s2], [s1, dup], [s2, dup], [other, s1], [s1, gone]].each do |student, observer|
      UserObservationLink.create!(student:, observer:, root_account: root, workflow_state: "active")
    end
    UserObservationLink.create!(student: s2, observer: gone, root_account: root, workflow_state: "deleted")
    extra = { other: other.id, dup: dup.id, gone: gone.id }
  when "records"
    sa.account_users.create!(user: admin)
    sub = root.sub_accounts.create!(name: "Dept")
    other, = mkuser.call("Other")
    dept, = mkuser.call("DeptAdmin")
    sub.account_users.create!(user: dept)
    course = sub.courses.create!(name: "Course", workflow_state: "available")
    course.enroll_student(s1, enrollment_state: "active")
    course.enroll_student(s2, enrollment_state: "invited")
    course.groups.create!(name: "Collaborators").add_user(s1)
    s1.favorites.create!(context: course)
    s1.set_preference(:course_nicknames, course.id, "Name")
    other.set_preference(:course_nicknames, course.id, "Nickname")
    more = root.courses.create!(name: "Second course", workflow_state: "available")
    more.enroll_student(s1, enrollment_state: "invited")
    more.enroll_student(s2, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { other: other.id, dept: dept.id }
  when "ownership"
    first, = mkuser.call("First")
    second, = mkuser.call("Second")
    gone, = mkuser.call("Removed")
    gone.update_columns(workflow_state: "deleted", deleted_at: now - 1.day)
    historical, = mkuser.call("Historical")
    UserPastLtiId.create!(user: historical, context: root, user_uuid: "previous-uuid", user_lti_id: "old-id", user_lti_context_id: "previous-lti")
    historical.user_services.create!(service: "google_drive", type: "DocumentService", visible: true, service_user_id: "g1", service_user_name: "Old")
    sub = root.sub_accounts.create!(name: "Dept")
    course = sub.courses.create!(name: "Conflict", workflow_state: "available")
    course.enroll_student(s1, enrollment_state: "active")
    course.enroll_student(s2, enrollment_state: "invited")
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { first: first.id, second: second.id, gone: gone.id, historical: historical.id }
  when "combine"
    fake, = mkuser.call("Fake")
    fake.update_columns(preferences: { fake_student: true })
    avatar, = mkuser.call("Avatar")
    avatar.update_columns(avatar_image_source: "external", avatar_image_url: "https://cdn.instructure.com/a.jpg",
                          avatar_image_updated_at: now, avatar_state: "submitted")
    pending, = mkuser.call("Pending")
    retired, = mkuser.call("Retired")
    pending.communication_channels.first.update_columns(path: "Sam@example.com", workflow_state: "unconfirmed")
    retired.communication_channels.first.update_columns(path: "Sam@example.com", workflow_state: "retired")
    s2.communication_channels.create!(path: "Sam@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    n = Notification.create!(name: "Assignment Due Date Changed", category: "Due Date")
    s1.communication_channels.first.notification_policies.create!(notification: n, frequency: "daily")
    extra = { avatar: avatar.id, fake: fake.id, pending: pending.id, retired: retired.id }
  when "merged"
    gone, = mkuser.call("Merged")
    kept, = mkuser.call("Kept")
    [gone, kept].each { |u| u.update_columns(workflow_state: "deleted", merged_into_user_id: s1.id) }
    UserAccountAssociation.where(user_id: gone.id).delete_all
    sa.account_users.create!(user: admin)
    extra = { gone: gone.id, kept: kept.id }
  when "k5"
    root.settings[:use_classic_font_in_k5] = { value: true }
    root.enable_as_k5_account!
    root.update_columns(settings: root.settings.merge(k5_accounts: [root.id], k5_classic_font_accounts: [root.id]))
    c = root.courses.create!(name: "K5", workflow_state: "available")
    c.enroll_student(s1, enrollment_state: "active")
    c.enroll_user(s2, "ObserverEnrollment", associated_user_id: s1.id, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
  when "update"
    s1.update_columns(avatar_image_source: "external", avatar_image_url: "https://cdn.instructure.com/a.jpg",
                      avatar_state: "submitted", show_user_services: false)
    s2.update_columns(uuid: nil, avatar_state: "locked")
    salt = "w23"
    digest = Digest::SHA1.hexdigest("test-password" + salt)
    s1_p.update_columns(authentication_provider_id: nil, password_auto_generated: true,
                        sis_ssha: "{SSHA}" + Base64.strict_encode64(digest + salt))
    root.enable_feature!(:persist_inferred_authentication_providers)
  when "profiles", "localized", "student_profiles"
    root.settings[:enable_profiles] = true
    root.save!
    private_user, = mkuser.call("Private")
    s1.profile.update!(bio: "Hello é <b> & one@example.com. example.org, https://a.io/a'b?q=x&v=2.\n> quoted text")
    s2.profile.update!(bio: "See (https://en.wikipedia.org/wiki/Example_(test)) and https://t.co/short/path")

    if ENV["CASESET"] == "localized"
      PluginSetting.create!(name: "google_drive", settings: {})
      s1.update!(show_user_services: true)
      s1.update!(locale: "es", name: "⟦unclosed", short_name: "⟦⟧Name⟦/⟧")
      s2.update!(locale: "es")
      root.enable_service(:avatars)
      root.save!
    end
    other = Account.create!(name: "Other")
    other.settings[:mfa_settings] = :required_for_admins
    other.save!
    [s1, admin].each do |u|
      u.pseudonyms.create!(account: other, unique_id: "other#{u.id}", password: "password123", password_confirmation: "password123")
    end
    other.account_users.create!(user: admin)
    s1.pseudonyms.create!(account: root, unique_id: "second", password: "password123", password_confirmation: "password123")
    unless ENV["CASESET"] == "student_profiles"
      s1.user_services.create!(service: "google_drive", type: "DocumentService", visible: true, service_user_id: "g1", service_user_name: "Sam")
      s1.user_services.create!(service: "diigo", type: "BookmarkService", service_user_id: "d1", service_user_name: "Sam")
    end
    courses = %w[Main Art Music].map do |name|
      c = root.courses.create!(name:, workflow_state: "available")
      c.enroll_teacher(s1, enrollment_state: "active")
      c.enroll_student(s2, enrollment_state: "active")
      c
    end
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: courses.first.id, private_user: private_user.id }
    extra[:student_view] = courses.first.student_view_student.id if ENV["CASESET"] == "student_profiles"
  when "directory"
    admin.update!(locale: "es", time_zone: "Lima")
    s1_p.update!(sis_user_id: "B", integration_id: "INT-A")
    s2_p.update!(sis_user_id: "A", integration_id: "INT-B")
    s1.pseudonyms.create!(account: root, unique_id: "aaa", password: "password123", password_confirmation: "password123")
    mkuser.call("Zed")
    mkuser.call("Bob")
    c = root.courses.create!(name: "Dates", workflow_state: "available", locale: "fr", start_at: now - 14.days, conclude_at: now + 30.days + 23.minutes)
    52.downto(1) { |i| root.courses.create!(name: "Sample #{i}", workflow_state: "available") }
    extra = { c: c.id }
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
