# frozen_string_literal: true
# Seeds a course, users, graded discussion topic with entry, and announcement
# for mobile_embed parity checks (slot 10).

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

topic = ann = root_topic = child = locked = entry = sec_topic = nil
Timecop.freeze(now) do
  topic = group.discussion_topics.create!(title: "Group Topic", message: "<p>gt</p>", user: student)
  entry = topic.reply_from(user: student, text: "reply in group")
  locked = group.discussion_topics.create!(title: "Locked Topic", message: "<p>lk</p>", user: student, lock_at: now - 1.day)
  group.wiki_pages.create!(title: "Group Page", body: "<p>gp</p>", user: student)
  ann = group.announcements.create!(title: "Group Ann", message: "<p>ga</p>", user: student)
  sec_topic = course.discussion_topics.new(title: "Sec Topic", message: "<p>sec</p>", user: teacher, is_section_specific: true)
  sec_topic.course_sections = [sec_b]
  sec_topic.save!
  root_topic = course.discussion_topics.create!(title: "Course Group Disc", message: "<p>cg</p>", user: teacher, group_category: cat)
  root_topic.publish! unless root_topic.published?
  child = root_topic.child_topics.find_by(context: group) || root_topic.refresh_subtopics && root_topic.child_topics.find_by(context: group)
end

cr_course = Course.create!(name: "CRCourse", account: root, workflow_state: "available")
cr_course.update!(conditional_release: true)
cr_course.enroll_teacher(teacher, enrollment_state: "active")
cr_topic = nil
Timecop.freeze(now) do
  cr_topic = cr_course.discussion_topics.build(title: "CR Graded", message: "<p>cr</p>", user: teacher)
  cr_topic.assignment = cr_course.assignments.build(title: "CR Graded", points_possible: 10, submission_types: "discussion_topic")
  cr_topic.save!
end

# an unpublished course page a student can't read (wiki_pages#show 401)
hidden = course.wiki_pages.create!(title: "Hidden Page", body: "<p>h</p>", workflow_state: "unpublished")
puts JSON.generate(
  hidden_url: hidden.url,
  hidden_id: hidden.id,
  cr_course_id: cr_course.id,
  cr_topic_id: cr_topic.id,
  now: now.iso8601,
  course_id: course.id,
  group_id: group.id,
  group2_id: group2.id,
  topic_id: topic.id,
  entry_id: entry.id,
  locked_id: locked.id,
  ann_id: ann.id,
  root_topic_id: root_topic.id,
  sec_topic_id: sec_topic.id,
  child_id: child&.id,
  teacher: t_ps,
  student: s_ps,
  other: x_ps,
  outsider: o_ps
)
