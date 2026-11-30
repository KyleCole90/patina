# frozen_string_literal: true
# Seeds graded topics in pairs (Rails gets a, Rust gets b) for
# http_diff_graded_update.py (slot 10). Prints one JSON line.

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
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "graded_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

course = Course.create!(name: "G", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
group = course.assignment_groups.create!(name: "AG")
pairs = {}
%w[points title publish due plain_title plain_message remove dates_graded].each do |k|
  pairs[k] = %w[a b].map do |side|
    a = course.assignments.create!(title: "G #{k}", points_possible: 5, submission_types: "discussion_topic", assignment_group: group, workflow_state: "published")
    # the discussion_topic submission type creates the topic
    t = a.reload.discussion_topic
    t.update!(message: "<p>m</p>", user: teacher, workflow_state: "active")
    t.id
  end
end
# ungraded topics that gain an assignment
%w[add add_form dates_add].each do |k|
  pairs[k] = %w[a b].map do
    course.discussion_topics.create!(title: "G #{k}", message: "<p>m</p>", user: teacher, workflow_state: "active").id
  end
end
cat = course.group_categories.create!(name: "GC")
grp = cat.groups.create!(name: "G1", context: course)
sec1 = course.course_sections.create!(name: "S1")
sec2 = course.course_sections.create!(name: "S2")
children = %w[a b].map do
  r = course.discussion_topics.create!(title: "G root", message: "<p>r</p>", user: teacher, group_category: cat)
  r.child_topics.first.id
end
puts({ group: grp.id, children: children, sections: [sec1.id, sec2.id], now: now.iso8601, group_id: group.id, course_id: course.id, teacher: t_tok, student: s_tok, pairs: pairs }.to_json)
