# frozen_string_literal: true
# Twin courses in America/Denver for assignment creates by a teacher with no time
# zone of their own (so Time.zone is the root account's, UTC).
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "CTZ Teacher")
teacher.pseudonyms.create!(unique_id: "ctz_t_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "CTZ #{side}", workflow_state: "available", time_zone: "America/Denver")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.require_assignment_group
  out["tz_#{side}"] = { course: course.id, group: course.assignment_groups.first.id }
end
puts "CTZ_FIXTURES=" + JSON.generate(out)
