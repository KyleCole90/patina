# frozen_string_literal: true
# Twin courses with the smart_search flag on: the Rails test server has no
# Bedrock credentials, so `smart_search_available?` is false and the course
# navigation has no Smart Search tab.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "SS Teacher")
teacher.pseudonyms.create!(unique_id: "ss_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "SS", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enable_feature!(:smart_search)
  out[side] = { course: course.id, sec0: course.default_section.id, teacher: teacher.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
