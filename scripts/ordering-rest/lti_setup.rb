# frozen_string_literal: true
# Gate 1 fixtures: lti_apps index and launch_definitions paged with
# BookmarkedCollection (name bookmarks carry ICU sort keys), as
# lti_app_api_spec pages them: account tools named like
# new_valid_external_tool's (8 uppercase letters), some with a W.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "lti_#{key}_#{tag}@example.com", account: Account.default)
  u
end
account = Account.default.sub_accounts.create!(name: "LTI #{tag}")
teacher = mk.call("LTI Teacher", "t")
student = mk.call("LTI Student", "s")
course = account.courses.create!(name: "LTI", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
names = %w[QWERTYUI ABCDEFGH WWWWAAAA ZXCVBNMW MNBVCXZA abcdefgh ABCDEFGH Tool\ 10]
names.each do |n|
  t = account.context_external_tools.new(name: n, consumer_key: "key", shared_secret: "secret")
  t.url = "http://www.example.com/basic_lti"
  t.save!
end
c = "/api/v1/courses/#{course.id}"
pl = "placements[]=assignment_selection&placements[]=link_selection"
cases = []
[3, 2].each do |pp|
  cases << ["index pp#{pp}", "GET", "#{c}/lti_apps?per_page=#{pp}", teacher.pseudonym.id, nil]
  cases << ["launch pp#{pp}", "GET", "#{c}/lti_apps/launch_definitions?per_page=#{pp}&#{pl}", teacher.pseudonym.id, nil]
end
cases << ["account index", "GET", "/api/v1/accounts/#{account.id}/lti_apps?per_page=3", teacher.pseudonym.id, nil]
cases << ["student launch", "GET", "#{c}/lti_apps/launch_definitions?per_page=3&#{pl}", student.pseudonym.id, nil]
puts "FIXTURES=" + JSON.generate(cases:, follow: true)
