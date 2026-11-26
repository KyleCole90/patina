# frozen_string_literal: true

# Wave 7 graphql gate 1 fixtures. Twin users ("r" for Rails, "u" for Rust)
# so writes can be compared by resulting DB state.
require "json"
Rails.cache.clear
root = Account.default
ts = Time.now.to_i
mk = lambda do |tag, prefs = nil|
  u = User.create!(name: "W7 #{tag}")
  u.update_column(:preferences, prefs) if prefs
  p = u.pseudonyms.create!(unique_id: "w7-#{tag}-#{ts}@example.com", account: root)
  { user_id: u.id, pseudonym_id: p.id }
end
out = {}
%w[r u].each do |s|
  out["fresh_#{s}"] = mk.call("fresh-#{s}")
  out["prefs_#{s}"] = mk.call("prefs-#{s}", { :discussions_splitscreen_view => true, "legacy" => 1, :x => [1] })
end
teacher = User.create!(name: "W7 Teacher")
tp = teacher.pseudonyms.create!(unique_id: "w7-teacher-#{ts}@example.com", account: root)
student = User.create!(name: "W7 Student")
sp = student.pseudonyms.create!(unique_id: "w7-student-#{ts}@example.com", account: root)
outsider = User.create!(name: "W7 Outsider")
op = outsider.pseudonyms.create!(unique_id: "w7-out-#{ts}@example.com", account: root)
course = root.courses.create!(name: "W7 Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
out["teacher"] = { user_id: teacher.id, pseudonym_id: tp.id }
out["student"] = { user_id: student.id, pseudonym_id: sp.id }
out["outsider"] = { user_id: outsider.id, pseudonym_id: op.id }
%w[r u].each do |s|
  t = course.discussion_topics.create!(title: "W7 open #{s}", user: teacher, workflow_state: "active")
  l = course.discussion_topics.create!(title: "W7 locked #{s}", user: teacher, workflow_state: "active",
                                       sort_order: "asc", sort_order_locked: true, expanded: true, expanded_locked: true)
  n = course.discussion_topics.create!(title: "W7 noparticipant #{s}", user: teacher, workflow_state: "active")
  [t, l].each { |x| [teacher, student].each { |u| x.update_or_create_participant(current_user: u) } }
  out["topic_#{s}"] = t.id
  out["locked_#{s}"] = l.id
  out["nopart_#{s}"] = n.id
end
puts JSON.generate(out)
