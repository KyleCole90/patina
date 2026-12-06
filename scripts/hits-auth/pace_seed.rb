# frozen_string_literal: true

# Gate 1 seed for hits-auth section/student enrollment paces: a course with
# a module of assignments, a published primary pace, a section pace with a
# finished publish, a student pace whose queued progress lost its job, and a
# second course with neither paces nor module items.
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

  mkuser = lambda do |name|
    u = User.create!(name:, workflow_state: "registered")
    p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
    tok = u.access_tokens.create!(purpose: "gate")
    [u, p, tok.full_token]
  end
  t, t_p, t_tok = mkuser.call("Teacher")
  s1, s1_p, s1_tok = mkuser.call("Sam")
  s2, = mkuser.call("Sue")
  s3, = mkuser.call("Sid")

  course = root.courses.create!(name: "Paced", workflow_state: "available", time_zone: "UTC",
                                start_at: now - 10.days, conclude_at: now + 60.days, restrict_enrollments_to_course_dates: true)
  course.update!(enable_course_paces: true)
  course.enroll_teacher(t, enrollment_state: "active")
  sec_a = course.course_sections.create!(name: "Section A")
  sec_b = course.course_sections.create!(name: "Section B")
  e1 = course.enroll_student(s1, section: sec_a, enrollment_state: "active")
  e2 = course.enroll_student(s2, section: sec_b, enrollment_state: "active")
  e3 = course.enroll_student(s3, enrollment_state: "active")

  mod = course.context_modules.create!(name: "Week 1")
  mod2 = course.context_modules.create!(name: "Week 2")
  a1 = course.assignments.create!(title: "Essay", points_possible: 10)
  a2 = course.assignments.create!(title: "Quiz-ish", points_possible: 2.5)
  a3 = course.assignments.create!(title: "Later", points_possible: 5)
  tag1 = mod.add_item(type: "assignment", id: a1.id)
  tag2 = mod.add_item(type: "assignment", id: a2.id)
  tag3 = mod2.add_item(type: "assignment", id: a3.id)

  primary = course.course_paces.create!(workflow_state: "active", published_at: now, exclude_weekends: false)
  [[tag1, 2], [tag2, 3], [tag3, 1]].each { |tag, d| primary.course_pace_module_items.create!(module_item: tag, duration: d) }

  pace_a = course.course_paces.create!(course_section: sec_a, workflow_state: "unpublished", end_date: now.to_date + 30)
  [[tag1, 4], [tag3, 5]].each { |tag, d| pace_a.course_pace_module_items.create!(module_item: tag, duration: d) }
  prog_a = Progress.create!(context: pace_a, tag: "course_pace_publish")
  prog_a.update_columns(workflow_state: "completed", completion: 100)

  pace_s2 = course.course_paces.create!(user: s2, workflow_state: "active", published_at: now)
  pace_s2.course_pace_module_items.create!(module_item: tag2, duration: 7)
  Progress.create!(context: pace_s2, tag: "course_pace_publish")

  other = root.courses.create!(name: "Other", workflow_state: "available")
  other_sec = other.course_sections.create!(name: "Elsewhere")
  bare = root.courses.create!(name: "Bare", workflow_state: "available", time_zone: "UTC")
  bare.enroll_teacher(t, enrollment_state: "active")
  bare_sec = bare.course_sections.create!(name: "Bare section")
  bare_e = bare.enroll_student(s3, section: bare_sec, enrollment_state: "active")

  puts JSON.generate({ root: root.id, t: t.id, t_p: t_p.id, t_tok:, s1_p: s1_p.id, s1_tok:, course: course.id,
                       sec_a: sec_a.id, sec_b: sec_b.id, default_sec: course.default_section.id, e1: e1.id, e2: e2.id, e3: e3.id,
                       tag1: tag1.id, tag2: tag2.id, tag3: tag3.id, pace_a: pace_a.id, pace_s2: pace_s2.id,
                       a_items: pace_a.course_pace_module_items.order(:id).pluck(:id),
                       other: other.id, other_sec: other_sec.id, bare: bare.id, bare_sec: bare_sec.id, bare_e: bare_e.id,
                       teacher_e: course.teacher_enrollments.first.id })
end
