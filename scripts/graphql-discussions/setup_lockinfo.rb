# frozen_string_literal: true
# Graded discussions with assignment overrides for topic lock_info parity.

require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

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
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "LockInfo", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
s1, s1_ps = make_user(root, "student1")
s2, s2_ps = make_user(root, "student2")
s3, s3_ps = make_user(root, "student3")
obs, obs_ps = make_user(root, "observer")
course.enroll_teacher(teacher, enrollment_state: "active")
sec_a = course.course_sections.create!(name: "A")
sec_b = course.course_sections.create!(name: "B")
course.enroll_student(s1, enrollment_state: "active", section: sec_a)
course.enroll_student(s2, enrollment_state: "active", section: sec_b)
course.enroll_student(s3, enrollment_state: "active")
oe = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", section: sec_a)
oe.update!(associated_user_id: s1.id)

def graded(course, title, now)
  t = course.discussion_topics.build(title: title, message: "<p>#{title}</p>", user: course.teachers.first)
  t.assignment = course.assignments.build(title: title, points_possible: 5, submission_types: "discussion_topic")
  t.save!
  t
end

Timecop.freeze(now) do
  # section override that locks for section A, open for B
  t1 = graded(course, "Sections", now)
  t1.assignment.update!(only_visible_to_overrides: true)
  o = t1.assignment.assignment_overrides.create!(set: sec_a, lock_at: now - 1.day, lock_at_overridden: true)
  t1.assignment.assignment_overrides.create!(set: sec_b, unlock_at: now + 2.days, unlock_at_overridden: true)
  # adhoc override with a future unlock for student2 and student3
  t2 = graded(course, "Adhoc", now)
  t2.assignment.update!(only_visible_to_overrides: true)
  ao = t2.assignment.assignment_overrides.create!(unlock_at: now + 1.day, unlock_at_overridden: true)
  ao.assignment_override_students.create!(user: s2)
  ao.assignment_override_students.create!(user: s3)
  # everyone else dates plus a section override without dates
  t3 = graded(course, "Mixed", now)
  t3.assignment.update!(lock_at: now - 2.days)
  t3.assignment.assignment_overrides.create!(set: sec_b, lock_at: now + 3.days, lock_at_overridden: true)
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  teacher: t_ps, s1: s1_ps, s2: s2_ps, s3: s3_ps, observer: obs_ps
)
