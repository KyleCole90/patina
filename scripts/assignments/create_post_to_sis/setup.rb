# frozen_string_literal: true
# Twin courses in a sub-account whose sis_default_grade_export is on, for API creates
# that leave post_to_sis out (or set it).
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
sub = account.sub_accounts.create!(name: "PTS sub #{tag}")
sub.settings[:sis_default_grade_export] = { locked: false, value: true }
sub.save!
teacher = User.create!(name: "PTS Teacher")
teacher.pseudonyms.create!(unique_id: "pts_t_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = sub.courses.create!(name: "PTS #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.require_assignment_group
  out["tz_#{side}"] = { course: course.id, group: course.assignment_groups.first.id }
end
puts "CTZ_FIXTURES=" + JSON.generate(out)
