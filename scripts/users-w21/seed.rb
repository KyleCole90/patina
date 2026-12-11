# frozen_string_literal: true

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
  root.settings[:can_add_pronouns] = true
  root.settings[:pronouns] = ["she/her", "they/them"]
  root.save!

  mkuser = lambda do |name, acct = root|
    u = User.create!(name:, workflow_state: "registered")
    p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
    u.communication_channels.create!(path: "#{name.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    [u, p]
  end

  s1, s1_p = mkuser.call("Sam")
  s2, s2_p = mkuser.call("Sue")
  admin, admin_p = mkuser.call("Admin")
  root.account_users.create!(user: admin)

  extra = {}

  if ENV["CASESET"] == "prof_upd"
    root.enable_feature!(:file_association_access)
    s1.update!(avatar_image_url: "http://www.example.com/images/thumbnails/5/abc?x=1", avatar_image_source: "attachment")
    s2.update!(avatar_image_source: "gravatar", avatar_image_url: "https://secure.gravatar.com/avatar/abc?s=50")
    acct_no_edit = Account.create!(name: "NoEdit")
    acct_no_edit.authentication_providers.create!(auth_type: "canvas")
    acct_no_edit.settings[:users_can_edit_name] = false
    acct_no_edit.save!
    ne, ne_p = mkuser.call("Bracken", acct_no_edit)
    c = root.courses.create!(name: "Main", workflow_state: "available")
    fake = c.student_view_student
    fake_p = fake.pseudonyms.create!(account: root, unique_id: "fake@example.com", password: "password123", password_confirmation: "password123")
    extra = { ne: ne.id, ne_p: ne_p.id, fake: fake.id, fake_p: fake_p.id, s1_ps: s1_p.id }
  end

  if ENV["CASESET"] == "show_w21"
    # Avatars enabled, password policy, admins_can_change_passwords, user_session_termination, temporary_enrollments
    root.enable_service(:avatars)
    root.settings[:password_policy] = { minimum_character_length: "12", maximum_login_attempts: "5" }
    root.settings[:admins_can_change_passwords] = true
    root.save!
    root.enable_feature!(:temporary_enrollments)
    root.enable_feature!(:user_session_termination)

    # Cross-account enrollment visibility (spec/integration/users_controller_spec.rb[1:3:5])
    sub_a = root.sub_accounts.create!(name: "Sub A")
    sub_b = root.sub_accounts.create!(name: "Sub B")
    c_a = sub_a.courses.create!(name: "Course A", workflow_state: "available")
    c_b = sub_b.courses.create!(name: "Course B", workflow_state: "available")
    c_a.enroll_student(s1, enrollment_state: "active")
    c_b.enroll_student(s1, enrollment_state: "active")
    sub_b_admin, sub_b_admin_p = mkuser.call("SubBAdmin")
    sub_b.account_users.create!(user: sub_b_admin)

    # Elementary K5 friendly_name (alt_name)
    sub_k5 = root.sub_accounts.create!(name: "K5 Sub")
    sub_k5.enable_as_k5_account!
    c_k5 = sub_k5.courses.create!(name: "Math 101", workflow_state: "available")
    c_k5.friendly_name = "Fun Math"
    c_k5.save!
    c_k5.enroll_student(s1, enrollment_state: "active")

    # Linked observer enrollment + observer without a login
    obs_no_login = User.create!(name: "NoLoginObs", workflow_state: "registered")
    obs_no_login.communication_channels.create!(path: "nologin@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    UserObservationLink.create_or_restore(observer: obs_no_login, student: s1, root_account: root)
    obs_enr = c_b.enroll_user(s2, "ObserverEnrollment", enrollment_state: "active")
    obs_enr.update!(associated_user: s1)

    # Temporary enrollment
    provider, provider_p = mkuser.call("Prov")
    c_b.enroll_teacher(provider, enrollment_state: "active")
    c_b.enroll_teacher(s2, enrollment_state: "active", allow_multiple_enrollments: true,
                       start_at: now - 1.day, end_at: now + 5.days, temporary_enrollment_source_user_id: provider.id)

    # Fake student enrollment
    fake = c_b.student_view_student

    # SSO login (google) + other-root login + unique_ids + MFA otp_secret_key
    root2 = Account.create!(name: "Other Root")
    root2.authentication_providers.create!(auth_type: "canvas")
    root2.settings[:password_policy] = { minimum_character_length: "10" }
    root2.save!
    # Also a second root with same name to test name ties
    root3 = Account.create!(name: "Other Root")
    root3.authentication_providers.create!(auth_type: "canvas")
    gp = root.authentication_providers.create!(auth_type: "google")
    s1.pseudonyms.create!(account: root, unique_id: "sam-google", authentication_provider: gp, password: "password123", password_confirmation: "password123")
    s1.pseudonyms.create!(account: root2, unique_id: "sam-other", password: "password123", password_confirmation: "password123")
    s1.otp_secret_key = "JBSWY3DPEHPK3PXP"
    s1.save!
    s1.update!(avatar_image_url: "https://ext.example.com/sam.png", avatar_image_source: "external", avatar_state: "approved")

    # Site admin viewer (tests PASSWORD_POLICIES and ACCOUNT_SELECT_OPTIONS with ties & custom policy)
    sa_u, sa_p = mkuser.call("SiteAdmin", sa)
    sa.account_users.create!(user: sa_u)

    # Deleted user merged into s1
    del_u, = mkuser.call("DeletedMerged")
    del_u.update_columns(workflow_state: "deleted", merged_into_user_id: s1.id)

    EnrollmentState.find_each(&:ensure_current_state)
    extra = {
      sub_b: sub_b.id, sub_b_admin_p: sub_b_admin_p.id,
      sa_u: sa_u.id, sa_p: sa_p.id,
      fake: fake.id, del_u: del_u.id, provider_p: provider_p.id
    }
  end

  if ENV["CASESET"] == "unreg_w21"
    # OAuthRequest rows for GET /oauth_success
    OAuthRequest.create!(token: "tok_ok", service: "google", user: s1, original_host_with_port: "www.example.com", return_url: "/courses")
    OAuthRequest.create!(token: "tok_host", service: "google", user: s1, original_host_with_port: "other.example.com", return_url: "/courses")
    OAuthRequest.create!(token: "tok_other_user", service: "google", user: s2, original_host_with_port: "www.example.com", return_url: "/courses")

    # ContentShare for POST /api/v1/users/:user_id/content_shares/:id/add_users
    c = root.courses.create!(name: "Share Course", workflow_state: "available")
    c.enroll_teacher(s1, enrollment_state: "active")
    exp = c.content_exports.create!(user: s1, export_type: "common_cartridge", settings: { "selected_content" => { "assignments" => ["1"] } })
    sent = s1.sent_content_shares.create!(content_export: exp, name: "Shared Quiz", read_state: "read", root_account: root)
    rec = s2.received_content_shares.create!(sender: s1, content_export: exp, name: "Shared Quiz", read_state: "unread", root_account: root)
    s3, s3_p = mkuser.call("Stu3")

    # Career experience root account & users
    croot = Account.create!(name: "Career Root")
    croot.authentication_providers.create!(auth_type: "canvas")
    csub = croot.sub_accounts.create!(name: "Career Sub")
    croot.settings[:horizon_account_ids] = [csub.id]
    croot.save!
    ccourse = csub.courses.create!(name: "Career 101", workflow_state: "available", horizon_course: true)
    acourse = croot.courses.create!(name: "Academic 101", workflow_state: "available", horizon_course: false)
    cu, cu_p = mkuser.call("CareerUser", croot)
    ccourse.enroll_student(cu, enrollment_state: "active")
    acourse.enroll_student(cu, enrollment_state: "active")
    lp, lp_p = mkuser.call("CareerLP", croot)
    ccourse.enroll_teacher(lp, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)

    # Site admin for POST /users/:user_id/messages
    sa_u, sa_p = mkuser.call("SiteAdmin", sa)
    sa.account_users.create!(user: sa_u)

    extra = {
      sent: sent.id, rec: rec.id, s3: s3.id, s3_p: s3_p.id,
      croot: croot.id, cu: cu.id, cu_p: cu_p.id, lp: lp.id, lp_p: lp_p.id,
      sa_u: sa_u.id, sa_p: sa_p.id
    }
  end

  if ENV["CASESET"] == "c1_w21"
    root.settings[:enable_name_pronunciation] = true
    root.settings[:allow_name_pronunciation_edit_for_students] = true
    root.enable_service(:avatars)
    root.save!
    c = root.courses.create!(name: "C1 Course", workflow_state: "available")
    c.enroll_student(s1, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    s1.enable_feature!(:high_contrast)
    s1.set_preference(:custom_colors, { "course_#{c.id}" => "#aaffaa", "user_#{s1.id}" => "#f0a" })
    s1.update!(avatar_image_url: "https://ext.example.com/s1.png", avatar_image_source: "external", avatar_state: "approved")
    s1.user_services.create!(service: "twitter", service_user_id: "12345", service_user_name: "samtw", visible: false)
    prof = s1.profile; prof.save!
    prof.links.create!(url: "https://example.com/old", title: "Old")
    # Notifications for toggle_disable_inbox / communication_update / notification_preferences
    Notification.create!(name: "Added To Conversation", category: "Added To Conversation")
    Notification.create!(name: "Conversation Message", category: "Conversation Message")
    Notification.create!(name: "Due Date", category: "Due Date")
    # Merge data for admin_split
    merged_from, = mkuser.call("MergedFrom")
    UserMergeData.create!(user: s1, from_user: merged_from, workflow_state: "active")
    cc1 = s1.communication_channels.first
    extra = { c: c.id, cc1: cc1.id, merged_from: merged_from.id }
  elsif ENV["CASESET"] == "d_w21"
    root.settings[:enable_profiles] = true
    root.settings[:enable_name_pronunciation] = true
    root.settings[:allow_name_pronunciation_edit_for_students] = true
    root.settings[:can_add_pronouns] = true
    root.settings[:pronouns_list] = ["she/her", "they/them"]
    root.settings[:outgoing_email_default_name] = "Custom Canvas Mail"
    root.settings[:fft_registration_url] = "https://teachers.example.com/signup"
    root.settings[:login_handle_name] = "Campus ID"
    root.save!
    Setting.set("registration_video", "https://video.example.com/intro")
    Setting.set("registration_video_url_with_play_params", "https://video.example.com/intro?autoplay=1")
    root.canvas_authentication_provider.update!(self_registration: "all")
    c = root.courses.create!(name: "Wave D Course")
    c.offer!
    c.enroll_student(s1, enrollment_state: "active")
    c.enroll_teacher(admin, enrollment_state: "active")
    c2 = root.courses.create!(name: "Wave D Course 2")
    c2.offer!
    c2.enroll_student(s1, enrollment_state: "active")
    s1.update!(pronouns: "they/them")
    s1.profile.update!(pronunciation: "sahm")
    # Observer observing s1 (for grades observed student pronouns)
    obs, obs_p = mkuser.call("ObsD")
    c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
    c2.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
    # Assignment with Zoom meeting URL + submission with anonymous & gravatar feedback
    asg = c.assignments.create!(title: "Zoom Asg", description: "Join https://acme.zoom.us/j/123456789?pwd=abc", due_at: Time.zone.now + 2.days, workflow_state: "published", submission_types: "online_text_entry")
    sub = asg.submit_homework(s1, submission_type: "online_text_entry", body: "hi")
    admin.update!(avatar_image_source: "gravatar", avatar_image_url: "https://secure.gravatar.com/avatar/adm?s=50")
    sub.submission_comments.create!(author: admin, comment: "Nice work!")
    # Pending access token + bouncing channel message for profile#settings
    dk = DeveloperKey.default
    tok = s1.access_tokens.create!(developer_key: dk, purpose: "Pending Tok")
    tok.update_column(:workflow_state, "pending")
    s1.preferences[:show_bouncing_channel_message] = true; s1.save!
    # Unconfirmed email channel for confirmations#re_send
    Notification.create!(name: "Confirm Email Communication Channel", category: "Registration")
    unconf_cc = s1.communication_channels.create!(path: "unconf_d@example.com", path_type: "email")
    unconf_cc.update_column(:workflow_state, "unconfirmed")
    # Fake student for merge test student error
    fake = c.student_view_student
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, obs: obs.id, obs_p: obs_p.id, unconf_cc: unconf_cc.id, fake: fake.id }
  elsif ENV["CASESET"] == "efg_w21"
    c = root.courses.create!(name: "EFG Course", workflow_state: "available")
    enr = c.enroll_student(s1, enrollment_state: "active")
    obs, obs_p = mkuser.call("Observer")
    UserObservationLink.create!(student: s1, observer: obs, root_account: root, workflow_state: "active")
    c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
    root.settings[:banned_email_domains] = ["banned.example.com"]
    root.save!
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, enr: enr.id, obs: obs.id, obs_p: obs_p.id }
  end

  puts JSON.generate({ **extra, root: root.id, sa: sa.id, s1: s1.id, s1_p: s1_p.id, s2: s2.id, s2_p: s2_p.id, admin: admin.id, admin_p: admin_p.id })
end
