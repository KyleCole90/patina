# frozen_string_literal: true
# Fixtures for wave 12 GET /api/v1/groups/:id/activity_stream with stream items (read-only).
require "json"
root = Account.default
tag = "w12act_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
other, op = mk.call("other")
course = root.courses.create!(name: "ACT", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
group = course.groups.create!(name: "AG")
group.add_user(student, "accepted")
group.discussion_topics.create!(title: "Group topic", message: "hello", user: student)
group.announcements.create!(title: "Group news", message: "news", user: teacher) rescue nil
puts({ "teacher" => tp.id, "student" => sp.id, "other" => op.id, "group" => group.id }.to_json)
