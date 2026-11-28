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

# Two identical courses: Rails writes to course "a", Rust to course "b".
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
out = { now: now.iso8601, teacher: t_ps, student: s_ps }
%w[a b].each do |k|
  course = Course.create!(name: "GW", account: root, workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  cat = course.group_categories.create!(name: "Set")
  g1 = course.groups.create!(name: "G1", group_category: cat)
  g1.add_user(student, "accepted")
  course.groups.create!(name: "G2", group_category: cat)
  root_topic = gtopic = nil
  Timecop.freeze(now) do
    root_topic = course.discussion_topics.create!(title: "Root", message: "<p>r</p>", user: teacher, group_category: cat)
    root_topic.refresh_subtopics
    gtopic = g1.discussion_topics.create!(title: "Mine", message: "<p>m</p>", user: student)
  end
  out["course_#{k}"] = course.id
  out["group_#{k}"] = g1.id
  out["root_#{k}"] = root_topic.id
  out["gtopic_#{k}"] = gtopic.id
  out["cat_#{k}"] = cat.id
end
puts JSON.generate(out)
