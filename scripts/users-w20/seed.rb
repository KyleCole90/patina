# frozen_string_literal: true

# Gate 1 seed for the wave 20 users area: a student with enrollments in
# every state, groups, pronouns and a time zone (users#show); an observer
# (users#grades for another user); avatars behind file_association_access;
# bookmarks; a career root account; a custom dashboard_url.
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
  Account.site_admin(force_create: true)
  root.update!(name: "Default Account", default_time_zone: "UTC")
  root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?
  root.settings[:can_add_pronouns] = true
  root.settings[:pronouns] = ["she/her", "they/them"]
  root.settings[:dashboard_url] = "https://dash.example.com/home"
  root.enable_service(:avatars) if ENV["CASESET"] == "avatar" # users#show and the layout still go to Rails with avatars
  root.save!
  root.enable_feature!(:file_association_access)

  mkuser = lambda do |name, acct = root|
    u = User.create!(name:, workflow_state: "registered")
    p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
    u.communication_channels.create!(path: "#{name.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
    [u, p]
  end
  t, t_p = mkuser.call("Teacher")
  s1, s1_p = mkuser.call("Sam")
  s2, s2_p = mkuser.call("Sue")
  o, o_p = mkuser.call("Olive")
  u, u_p = mkuser.call("Outsider")
  admin, admin_p = mkuser.call("Admin")
  root.account_users.create!(user: admin)
  s1.update!(pronouns: "she/her", time_zone: "America/Denver", avatar_image_url: "http://www.example.com/images/thumbnails/5/abc?x=1", avatar_image_source: "attachment")
  s2.update!(avatar_image_url: "https://ext.example.com/pic.png", avatar_image_source: "external")
  s2.update_columns(sortable_name: nil)

  mk = ->(name, **kw) { root.courses.create!(name:, workflow_state: "available", **kw) }
  c = mk.call("Main", course_code: "MAIN")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active")
  sec_b = c.course_sections.create!(name: "Section B")
  c.enroll_student(s1, section: sec_b, enrollment_state: "active", allow_multiple_enrollments: true)
  e = c.enroll_user(o, "ObserverEnrollment", enrollment_state: "active")
  e.update!(associated_user: s1)
  UserObservationLink.create_or_restore(observer: o, student: s1, root_account: root)

  mk.call("Invited").enroll_student(s1)
  mk.call("Done").enroll_student(s1, enrollment_state: "completed")
  concluded = mk.call("Concluded")
  concluded.enroll_student(s1, enrollment_state: "active")
  concluded.update_columns(workflow_state: "completed")
  future = mk.call("Future", start_at: now + 30.days, restrict_enrollments_to_course_dates: true)
  future.enroll_student(s1, enrollment_state: "active")
  ended = mk.call("Ended", conclude_at: now - 2.days, restrict_enrollments_to_course_dates: true)
  ended.enroll_student(s1, enrollment_state: "active")
  mk.call("Paused").enroll_student(s1, enrollment_state: "inactive")
  role = root.roles.create!(name: "Auditor <b>", base_role_type: "StudentEnrollment")
  mk.call("Custom").enroll_user(s1, "StudentEnrollment", role:, enrollment_state: "active")
  mk.call("Helping").enroll_user(s1, "TaEnrollment", enrollment_state: "active")
  mk.call("Designing").enroll_user(s1, "DesignerEnrollment", enrollment_state: "active")
  unpub = root.courses.create!(name: "Unpublished")
  unpub.enroll_student(s1, enrollment_state: "active")
  EnrollmentState.find_each(&:ensure_current_state)

  gc = c.group_categories.create!(name: "Teams")
  g = c.groups.create!(name: "Team <1>", group_category: gc)
  g.add_user(s1, "accepted")
  g.add_user(s2, "accepted")
  ag = root.groups.create!(name: "Account club")
  ag.add_user(s1, "accepted")

  # assignments and grades for users#grades
  a = c.assignments.create!(title: "Essay", points_possible: 10)
  a.grade_student(s1, grade: 8, grader: t)

  # bookmarks
  s1b = Bookmarks::Bookmark.create!(user_id: s1.id, name: "One", url: "/courses/#{c.id}", data: { "a" => 1 })
  Bookmarks::Bookmark.create!(user_id: s1.id, name: "Two", url: "/courses/#{c.id}/pages", data: nil)
  Bookmarks::Bookmark.create!(user_id: s1.id, name: "Three <x>", url: "http://x.example.com/?a=1&b=2", data: { "list" => [1, "two", nil] })
  s2b = Bookmarks::Bookmark.create!(user_id: s2.id, name: "Sue's", url: "/", data: nil)

  # a career root account
  root2 = Account.create!(name: "Career")
  root2.authentication_providers.create!(auth_type: "canvas")
  root2.settings[:horizon_account_ids] = [root2.id]
  root2.save!
  cu, cu_p = mkuser.call("Cora", root2)
  deleted_cu, deleted_cu_p = mkuser.call("Dex", root2)
  CanvasCareer::UserExperience.create!(user: deleted_cu, root_account: root2).destroy
  active_cu, active_cu_p = mkuser.call("Ace", root2)
  CanvasCareer::UserExperience.create!(user: active_cu, root_account: root2)

  puts JSON.generate({ root: root.id, root2: root2.id, course: c.id, t_p: t_p.id, s1_p: s1_p.id, s2_p: s2_p.id, o_p: o_p.id, u_p: u_p.id,
                       admin_p: admin_p.id, cu_p: cu_p.id, dcu_p: deleted_cu_p.id, acu_p: active_cu_p.id,
                       s1: s1.id, s2: s2.id, t: t.id, o: o.id, u: u.id, admin: admin.id,
                       s1b: s1b.id, s2b: s2b.id, group: g.id })
end
