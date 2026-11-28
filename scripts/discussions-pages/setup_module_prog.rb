# frozen_string_literal: true
# Seeds a course with modules + must_view requirements on discussions & wiki pages
# for context_module_action / student module progression parity checks (slot 10).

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

course = Course.create!(name: "ModProgCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
s1, s1_ps = make_user(root, "student1")
s2, s2_ps = make_user(root, "student2")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

m1 = nil
m2 = nil
m3 = nil
t1 = nil
t2 = nil
t3 = nil
p1 = nil
Timecop.freeze(now) do
  t1 = course.discussion_topics.create!(title: "ModTopic1", message: "<p>one</p>", user: teacher)
  t2 = course.discussion_topics.create!(title: "ModTopic2", message: "<p>two</p>", user: teacher)
  t3 = course.discussion_topics.create!(title: "ModTopic3", message: "<p>three</p>", user: teacher)
  p1 = course.wiki_pages.create!(title: "ModPage1", body: "<p>page one</p>", workflow_state: "active")

  m1 = course.context_modules.create!(name: "Module 1")
  tag1 = m1.add_item(type: "discussion_topic", id: t1.id)
  m1.completion_requirements = [{ id: tag1.id, type: "must_view" }]
  m1.save!

  m2 = course.context_modules.create!(name: "Module 2")
  m2.add_item(type: "discussion_topic", id: t2.id)
  m2.prerequisites = [{ id: m1.id, type: "context_module", name: m1.name }]
  m2.save!

  m3 = course.context_modules.create!(name: "Module 3")
  tag3 = m3.add_item(type: "wiki_page", id: p1.id)
  m3.add_item(type: "discussion_topic", id: t3.id)
  m3.completion_requirements = [{ id: tag3.id, type: "must_view" }]
  m3.save!
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  m1_id: m1.id,
  m2_id: m2.id,
  m3_id: m3.id,
  t1_id: t1.id,
  t2_id: t2.id,
  t3_id: t3.id,
  p1_url: p1.url,
  s1_id: s1.id,
  s2_id: s2.id,
  teacher: t_ps,
  student1: s1_ps,
  student2: s2_ps
)
