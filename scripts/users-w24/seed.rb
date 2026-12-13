# frozen_string_literal: true

# Gate 1 seed for wave 24 users-accounts (CASESET picks the extra rows).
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
  sub = root.sub_accounts.create!(name: "Sub")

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
  when "enr"
    t, t_p = mkuser.call("Teach")
    obs, obs_p = mkuser.call("Olly")
    s3, s3_p = mkuser.call("Stan")
    s4, s4_p = mkuser.call("Stella")
    new_u, new_p = mkuser.call("Nina")
    ed, ed_p = mkuser.call("Ed")
    UserObservationLink.create_or_restore(observer: obs, student: ed, root_account: root)
    Favorite.create!(user: ed, context: root.courses.create!(name: "EdFav", workflow_state: "available").tap { |x| x.enroll_student(ed, enrollment_state: "active") })
    root.settings[:self_enrollment] = "any"
    root.save!
    c = sub.courses.create!(name: "Main", workflow_state: "available")
    c.update!(self_enrollment: true)
    sec2 = c.course_sections.create!(name: "Second")
    c.enroll_teacher(t, enrollment_state: "active")
    a1 = c.assignments.create!(title: "A1", points_possible: 10, workflow_state: "published", due_at: now + 3.days)
    c.assignments.create!(title: "A2", points_possible: 5, workflow_state: "published")
    UserObservationLink.create_or_restore(observer: obs, student: s1, root_account: root)
    UserObservationLink.create_or_restore(observer: obs, student: s4, root_account: root)
    e1 = c.enroll_student(s1, enrollment_state: "active")
    e2 = c.enroll_student(s2, enrollment_state: "active")
    e3 = c.enroll_student(s3, enrollment_state: "active")
    e4 = c.enroll_student(s4, enrollment_state: "active")
    e4.deactivate
    inv = c.enroll_student(new_u, enrollment_state: "invited")
    # favorites, scores, an appointment, a restricted group and an override
    other = root.courses.create!(name: "Fav", workflow_state: "available")
    other.enroll_student(s2, enrollment_state: "active")
    other.enroll_student(s4, enrollment_state: "active")
    Favorite.create!(user: s2, context: other)
    Favorite.create!(user: s4, context: other)
    Favorite.create!(user: obs, context: other)
    other.enroll_student(obs, enrollment_state: "active")
    ScoreMetadata.where(score_id: Score.where(enrollment_id: [e1.id, e2.id, e3.id]).select(:id)).delete_all
    Score.where(enrollment_id: [e1.id, e2.id, e3.id]).delete_all
    Score.create!(enrollment: e1, current_score: 80, final_score: 70, course_score: true)
    Score.create!(enrollment: e2, current_score: 60, final_score: 50, course_score: true)
    cat = c.group_categories.create!(name: "Projects", self_signup: "restricted")
    g = c.groups.create!(name: "G1", group_category: cat)
    g.add_user(s1, "accepted")
    g.add_user(s2, "accepted")
    ag = AppointmentGroup.create!(title: "Office", contexts: [c], new_appointments: [[now + 2.days, now + 2.days + 1.hour]])
    ag.publish!
    ag.appointments.first.reserve_for(s1, t)
    ov = a1.assignment_overrides.create!(set_type: "ADHOC")
    ov.assignment_override_students.create!(user: s3)
    ov.assignment_override_students.create!(user: s2)
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, sec2: sec2.id, t: t.id, t_p: t_p.id, obs: obs.id, obs_p: obs_p.id, s3: s3.id, s3_p: s3_p.id,
              s4: s4.id, s4_p: s4_p.id, new_u: new_u.id, new_p: new_p.id, e1: e1.id, e2: e2.id, e3: e3.id, e4: e4.id,
              inv: inv.id, code: c.self_enrollment_code, other: other.id, ed: ed.id, ed_p: ed_p.id }
  when "dates"
    t, t_p = mkuser.call("Teach")
    tmp, tmp_p = mkuser.call("Tmp")
    term = root.enrollment_terms.create!(name: "T1", start_at: now - 30.days, end_at: now + 60.days)
    c = root.courses.create!(name: "Paced", workflow_state: "available", enrollment_term: term)
    c.enable_course_paces = true
    c.save!
    sec = c.default_section
    sec2 = c.course_sections.create!(name: "Late", start_at: now - 20.days, end_at: now + 20.days, restrict_enrollments_to_section_dates: true)
    c.enroll_teacher(t, enrollment_state: "active")
    c.enroll_student(s1, enrollment_state: "active", section: sec2)
    pairing = TemporaryEnrollmentPairing.create!(root_account: root, created_by: admin, ending_enrollment_state: "completed")
    te = c.enroll_student(tmp, enrollment_state: "active", section: sec2)
    te.update_columns(temporary_enrollment_source_user_id: s1.id, temporary_enrollment_pairing_id: pairing.id,
                      start_at: now - 10.days, end_at: now + 2.days)
    c.course_paces.create!(workflow_state: "active", published_at: now)
    c.course_paces.create!(course_section: sec2, workflow_state: "active", published_at: now)
    term2 = root.enrollment_terms.create!(name: "T2", start_at: now - 30.days, end_at: now + 60.days)
    c2 = root.courses.create!(name: "Paced2", workflow_state: "available", enrollment_term: term2)
    c2.enable_course_paces = true
    c2.save!
    c2.enroll_student(s2, enrollment_state: "active")
    c2.course_paces.create!(workflow_state: "active", published_at: now)
    target = root.courses.create!(name: "Target", workflow_state: "available", enrollment_term: term)
    target.assignments.create!(title: "TA", points_possible: 10, workflow_state: "published", due_at: now + 5.days)
    target.enroll_teacher(t, enrollment_state: "active")
    EnrollmentState.find_each(&:ensure_current_state)
    extra = { c: c.id, sec: sec.id, sec2: sec2.id, term: term.id, term2: term2.id, t: t.id, t_p: t_p.id, tmp: tmp.id, te: te.id, target: target.id }
  end

  puts JSON.generate({ **extra, root: root.id, sa: sa.id, sub: sub.id, s1: s1.id, s1_p: s1_p.id, s2: s2.id, s2_p: s2_p.id, admin: admin.id, admin_p: admin_p.id })
end
