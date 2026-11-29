# frozen_string_literal: true
# Seeds a course, users, graded discussion topic with entry, and announcement
# graded group discussions for group show parity (slot 6).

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

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "GroupCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
other, x_ps = make_user(root, "other")
outsider, o_ps = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
sec_b = course.course_sections.create!(name: "Section B")
course.enroll_student(other, enrollment_state: "active", section: sec_b)

cat = course.group_categories.create!(name: "Set 1")
group = course.groups.create!(name: "Group A", group_category: cat)
group.add_user(student, "accepted")
group2 = course.groups.create!(name: "Group B", group_category: cat)
group2.add_user(other, "accepted")

g_root = g_child = u_root = u_child = p_root = p_child = nil
Timecop.freeze(now) do
  g_root = course.discussion_topics.build(title: "Graded Group", message: "<p>gg</p>", user: teacher, group_category: cat)
  a = course.assignments.build(title: "Graded Group", points_possible: 10, submission_types: "discussion_topic")
  a.saved_by = :discussion_topic
  g_root.assignment = a
  g_root.save!
  g_root.publish! unless g_root.published?
  g_root.refresh_subtopics
  g_child = g_root.child_topics.find_by(context: group)
  # a graded group topic whose assignment is unpublished (no SpeedGrader link)
  u_root = course.discussion_topics.build(title: "Unpub Graded", message: "<p>ug</p>", user: teacher, group_category: cat)
  a = course.assignments.build(title: "Unpub Graded", points_possible: 5, submission_types: "discussion_topic")
  a.saved_by = :discussion_topic
  u_root.assignment = a
  u_root.save!
  u_root.refresh_subtopics
  u_child = u_root.child_topics.find_by(context: group)
  # graded with peer reviews and a rubric
  p_root = course.discussion_topics.build(title: "Peer Graded", message: "<p>pg</p>", user: teacher, group_category: cat)
  a = course.assignments.build(title: "Peer Graded", points_possible: 5, submission_types: "discussion_topic", peer_reviews: true)
  a.saved_by = :discussion_topic
  p_root.assignment = a
  p_root.save!
  p_root.publish! unless p_root.published?
  p_root.refresh_subtopics
  p_child = p_root.child_topics.find_by(context: group)
  rubric = Rubric.create!(context: course, title: "R", data: [{ points: 5, description: "c", id: "c1", ratings: [{ points: 5, description: "full", id: "r1" }] }])
  rubric.associate_with(p_root.reload.assignment, course, purpose: "grading")
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  group_id: group.id,
  group2_id: group2.id,
  g_child_id: g_child.id,
  u_child_id: u_child.id,
  p_child_id: p_child.id,
  g_child2_id: g_root.child_topics.find_by(context: group2).id,
  teacher: t_ps,
  student: s_ps,
  other: x_ps,
  outsider: o_ps
)
