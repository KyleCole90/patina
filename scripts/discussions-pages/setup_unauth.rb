# frozen_string_literal: true
# Seeds courses/users/topics for unauthorized HTML & tab-disabled parity checks (slot 10).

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

course = Course.create!(name: "UnauthCourse", account: root, workflow_state: "available")
pub_course = Course.create!(name: "Pub <Course>", account: root, workflow_state: "available", is_public: true)
unpub_course = Course.create!(name: "UnpubCourse", account: root, workflow_state: "claimed")
ann_off_course = Course.create!(
  name: "AnnOffCourse",
  account: root,
  workflow_state: "available",
  tab_configuration: [{ id: Course::TAB_ANNOUNCEMENTS, hidden: true }]
)

teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")

[course, pub_course, unpub_course, ann_off_course].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
end

student_role = Role.get_built_in_role("StudentEnrollment", root_account_id: root.id)
%w[read_forum moderate_forum post_to_forum create_forum].each do |perm|
  RoleOverride.create!(account: root, role: student_role, permission: perm, enabled: false)
end

topic = nil
Timecop.freeze(now) do
  topic = course.discussion_topics.create!(title: "T1", message: "hello", user: teacher)
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  pub_course_id: pub_course.id,
  unpub_course_id: unpub_course.id,
  ann_off_course_id: ann_off_course.id,
  topic_id: topic.id,
  teacher: t_ps,
  student: s_ps,
  outsider: o_ps
)
