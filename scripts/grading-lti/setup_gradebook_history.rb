# frozen_string_literal: true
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

root = Account.default
course = root.courses.create!(name: "GB History Diff Course", workflow_state: "available")

def mk_user(name, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root)
  [u, p.id]
end

teacher, teacher_p = mk_user("GBH Teacher", root)
course.enroll_teacher(teacher, enrollment_state: "active")
student1, student1_p = mk_user("GBH Student 1", root)
course.enroll_student(student1, enrollment_state: "active")
student2, _ = mk_user("GBH Student 2", root)
course.enroll_student(student2, enrollment_state: "active")
grader, _ = mk_user("GBH Grader", root)
course.enroll_teacher(grader, enrollment_state: "active")
outsider, outsider_p = mk_user("GBH Outsider", root)

a1 = course.assignments.create!(title: "History A1", points_possible: 100, workflow_state: "published")
a2 = course.assignments.create!(title: "History A2", points_possible: 50, workflow_state: "published")

now = Time.zone.now
today = now.strftime("%Y-%m-%d")
yesterday = now - 24.hours

s1 = a1.submit_homework(student1)
s1.with_versioning(explicit: true) do
  s1.update!(graded_at: now - 1.hour, grader_id: grader.id, score: 85, grade: "85")
end
s1.with_versioning(explicit: true) do
  s1.update!(graded_at: now, grader_id: grader.id, score: 95, grade: "95")
end

s2 = a1.submit_homework(student2)
s2.with_versioning(explicit: true) do
  s2.update!(graded_at: now, grader_id: -50, score: 100, grade: "100")
end

s3 = a2.submit_homework(student1)
s3.with_versioning(explicit: true) do
  s3.update!(graded_at: yesterday, grader_id: grader.id, score: 40, grade: "40")
end

puts({
  root_id: root.id,
  course_id: course.id,
  a1_id: a1.id,
  a2_id: a2.id,
  student1_id: student1.id,
  grader_id: grader.id,
  today:,
  teacher_p:,
  student_p: student1_p,
  outsider_p:,
}.to_json)
