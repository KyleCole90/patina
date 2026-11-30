# frozen_string_literal: true
# A threaded topic with an entry chain at the maximum depth.

require "json"

now = Time.utc(2026, 11, 23, 12, 0, 0)

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  [u, u.pseudonyms.create!(unique_id: "#{name}_#{rand(1_000_000)}@example.com", account: root, workflow_state: "active").id]
end
course = Course.create!(name: "Depth", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
leaves = %w[a b].map do |side|
  topic = course.discussion_topics.create!(title: "Deep #{side}", message: "<p>d</p>", user: teacher, discussion_type: "threaded")
  e = topic.discussion_entries.create!(message: "root", user: teacher)
  (DiscussionEntry::MAX_DEPTH - 1).times { e = topic.discussion_entries.create!(message: "r", user: teacher, parent_entry: e) }
  [topic.id, e.id]
end
puts JSON.generate(now: now.iso8601, course_id: course.id, teacher: t_tok, leaves: leaves)
