# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w20-modules gate 1 (pacing, grading periods,
# grading standards pages). Prints one JSON line of ids.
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
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
sub = root.sub_accounts.create!(name: "Sub")

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/[^a-z0-9]+/, ".")}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
students = %w[Zed Amy Bob Cara Dan].map { |n| make_user(root, "Student #{n}") }

course = root.courses.create!(name: "Paced", workflow_state: "available")
course.update!(enable_course_paces: true, time_zone: "UTC")
course.enroll_teacher(teacher, enrollment_state: "active")
sec_a = course.course_sections.create!(name: "Section A")
sec_b = course.course_sections.create!(name: "Section B")
students.each_with_index do |(u, _), i|
  course.enroll_student(u, enrollment_state: "active", section: (i.even? ? sec_a : sec_b))
end
# Bob in both sections
course.enroll_student(students[2][0], enrollment_state: "active", section: sec_a, allow_multiple_enrollments: true)
mod = course.context_modules.create!(name: "M1")
asgs = (1..3).map do |i|
  a = course.assignments.create!(title: "A#{i}", points_possible: 10, workflow_state: "published",
                                 due_at: Time.utc(2026, 4, i), submission_types: "online_text_entry")
  mod.add_item(type: "assignment", id: a.id)
  a
end
primary = course.course_paces.create!(workflow_state: "active", published_at: Time.utc(2026, 4, 1))
course.context_module_tags.can_have_assignment.not_deleted.each do |t|
  primary.course_pace_module_items.create!(module_item: t, duration: 2)
end
sec_pace = course.course_paces.create!(workflow_state: "active", course_section: sec_b, published_at: Time.utc(2026, 4, 1))
# an individual pace for Dan: kept out of the bulk view
dan_pace = course.course_paces.create!(workflow_state: "active", user: students[4][0], published_at: Time.utc(2026, 4, 1))
# no progress on the section pace: show raises on `nil.queued?`
Progress.where(context: sec_pace).delete_all

bd1 = course.blackout_dates.create!(start_date: Date.new(2026, 4, 10), end_date: Date.new(2026, 4, 12), event_title: "Break")
bd2 = course.blackout_dates.create!(start_date: Date.new(2026, 5, 1), end_date: Date.new(2026, 5, 1), event_title: "Day off")
# queued publish progresses with no job id, and with a job that's gone
nojob_pace = course.course_paces.create!(workflow_state: "active", user: students[1][0], published_at: Time.utc(2026, 4, 1))
Progress.create!(context: nojob_pace, tag: "course_pace_publish", workflow_state: "queued")
gone_pace = course.course_paces.create!(workflow_state: "active", user: students[3][0], published_at: Time.utc(2026, 4, 1))
Progress.create!(context: gone_pace, tag: "course_pace_publish", workflow_state: "queued", delayed_job_id: 987_654)

# a second paced course with the draft flag on, with no section pace
draft = root.courses.create!(name: "Draft", workflow_state: "available")
draft.update!(enable_course_paces: true, time_zone: "UTC")
draft.enroll_teacher(teacher, enrollment_state: "active")
draft_sec = draft.course_sections.create!(name: "Draft Section")
root.enable_feature!(:course_pace_draft_state)

# grading periods: the root account's set, a course with its own set, and
# one without
set = root.grading_period_groups.create!(title: "Year", weighted: true)
p1 = set.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 31), close_date: Time.utc(2026, 4, 5))
p2 = set.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 4, 1), end_date: Time.utc(2026, 6, 30), close_date: Time.utc(2026, 7, 5))
set.grading_periods.create!(title: "Q4", start_date: Time.utc(2026, 10, 1), end_date: Time.utc(2026, 12, 31), close_date: Time.utc(2027, 1, 31))
gcourse = root.courses.create!(name: "Graded", workflow_state: "available")
gcourse.enroll_teacher(teacher, enrollment_state: "active")
gcourse.enroll_student(students[0][0], enrollment_state: "active")
gset = GradingPeriodGroup.create!(course: gcourse, title: "Legacy")
gp1 = gset.grading_periods.create!(title: "Term 1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 1))
gcourse.assignments.create!(title: "G1", points_possible: 10, workflow_state: "published", due_at: Time.utc(2026, 2, 1))
# a term on the root set, with a graded course, for the set's destroy
term = root.enrollment_terms.create!(name: "T26", grading_period_group: set)
tcourse = root.courses.create!(name: "Termed", workflow_state: "available", enrollment_term: term)
tcourse.enroll_teacher(teacher, enrollment_state: "active")
tcourse.enroll_student(students[2][0], enrollment_state: "active")
ta = tcourse.assignments.create!(title: "T1", points_possible: 10, workflow_state: "published", due_at: Time.utc(2026, 11, 1))
ta.grade_student(students[2][0], grade: 7, grader: teacher)
bare = root.courses.create!(name: "Bare", workflow_state: "available")
bare.enroll_teacher(teacher, enrollment_state: "active")
bare.enroll_student(students[1][0], enrollment_state: "active")
bare.assignments.create!(title: "B1", points_possible: 5, workflow_state: "published", due_at: Time.utc(2026, 5, 1))

# pacing in a course zone past UTC (Kolkata, +05:30), with course dates
# that fall on another day there, read by a teacher in Denver
zteacher, zteacher_p = make_user(root, "Teacher Zone")
zteacher.update!(time_zone: "America/Denver")
zcourse = root.courses.create!(name: "Zoned", workflow_state: "available", time_zone: "Asia/Kolkata",
                               restrict_enrollments_to_course_dates: true,
                               start_at: Time.utc(2026, 3, 1, 20, 0), conclude_at: Time.utc(2026, 6, 30, 0, 0))
zcourse.update!(enable_course_paces: true)
[teacher, zteacher].each { |t| zcourse.enroll_teacher(t, enrollment_state: "active") }
zsec = zcourse.course_sections.create!(name: "Z Section", start_at: Time.utc(2026, 3, 2, 22, 0), end_at: Time.utc(2026, 5, 1, 3, 0))
zcourse.enroll_student(students[0][0], enrollment_state: "active", section: zsec)
zmod = zcourse.context_modules.create!(name: "ZM")
2.times do |i|
  a = zcourse.assignments.create!(title: "Z#{i}", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry")
  zmod.add_item(type: "assignment", id: a.id)
end
zprimary = zcourse.course_paces.create!(workflow_state: "active", published_at: Time.utc(2026, 3, 1))
zcourse.context_module_tags.can_have_assignment.not_deleted.each do |t|
  zprimary.course_pace_module_items.create!(module_item: t, duration: 3)
end
zsec_pace = zcourse.course_paces.create!(workflow_state: "active", course_section: zsec, published_at: Time.utc(2026, 3, 1),
                                         hard_end_dates: true, end_date: Date.new(2026, 4, 20))
zcourse.calendar_events.create!(title: "Z holiday", start_at: Time.utc(2026, 3, 9, 20, 0), end_at: Time.utc(2026, 3, 10, 20, 0), blackout_date: true)

# a module course with no paces
mcourse = root.courses.create!(name: "Moduled", workflow_state: "available")
mcourse.enroll_teacher(teacher, enrollment_state: "active")
mcourse.enroll_student(students[0][0], enrollment_state: "active")
mm1 = mcourse.context_modules.create!(name: "MM1")
mm2 = mcourse.context_modules.create!(name: "MM2")
ma = (1..2).map { |i| mcourse.assignments.create!(title: "MA#{i}", points_possible: 5, workflow_state: "published") }
mtag1 = mm1.add_item(type: "assignment", id: ma[0].id)
mtag2 = mm1.add_item(type: "context_module_sub_header", title: "Header")
mm1.update!(completion_requirements: [{ id: mtag1.id, type: "must_submit" }])

puts JSON.generate(
  root: root.id, sub: sub.id, admin: admin.id, admin_p: admin_p.id, teacher: teacher.id, teacher_p: teacher_p.id,
  s1: students[0][0].id, s1_p: students[0][1].id, s2: students[1][0].id, s2_p: students[1][1].id,
  course: course.id, sec_a: sec_a.id, sec_b: sec_b.id, primary: primary.id, sec_pace: sec_pace.id, dan_pace: dan_pace.id,
  draft: draft.id, draft_sec: draft_sec.id,
  s1_enr: course.student_enrollments.find_by(user: students[0][0]).id,
  draft_teacher_enr: draft.teacher_enrollments.first.id, set: set.id, p1: p1.id, p2: p2.id,
  gcourse: gcourse.id, gset: gset.id, gp1: gp1.id, bare: bare.id, term: term.id, tcourse: tcourse.id,
  zteacher: zteacher.id, zteacher_p: zteacher_p.id, zcourse: zcourse.id, zsec: zsec.id,
  bd1: bd1.id, bd2: bd2.id,
  mcourse: mcourse.id, mm1: mm1.id, mm2: mm2.id, ma2: ma[1].id, mtag1: mtag1.id, mtag2: mtag2.id,
  nojob_pace: nojob_pace.id, gone_pace: gone_pace.id,
  zprimary: zprimary.id, zsec_pace: zsec_pace.id,
  ztags: zcourse.context_module_tags.not_deleted.order(:position).pluck(:id)
)
