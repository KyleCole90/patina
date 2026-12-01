# frozen_string_literal: true

# Twin fixtures: assignments_spec "when user and course are in different timezones".
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16tz_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  teacher = User.create!(name: "teacher", short_name: "teacher", sortable_name: "teacher", time_zone: "America/New_York")
  tp = teacher.pseudonyms.create!(unique_id: "#{tag}_teacher_#{side}@example.com", account: root)
  course = root.courses.create!(name: "TZ", course_code: "TZ", workflow_state: "available", time_zone: "America/Los_Angeles")
  course.enroll_teacher(teacher, enrollment_state: "active")
  ag = course.assignment_groups.create!(name: "Assignments")
  { "teacher_pid" => tp.id, "teacher_id" => teacher.id, "course_id" => course.id, "ag_id" => ag.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
