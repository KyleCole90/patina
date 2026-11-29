# frozen_string_literal: true
# Fixture for the CSP wiki page parity diff (content_security_policy_spec).
require "json"
acct = Account.create!(name: "csp account")
acct.enable_feature!(:javascript_csp)
acct.enable_csp!
course = acct.courses.create!(name: "csp course")
user = User.create!(name: "csp user")
user.accept_terms
user.register!
pseudo = acct.pseudonyms.create!(user:, unique_id: "csp#{rand(1e9.to_i)}@example.com")
course.enroll_user(user, "TeacherEnrollment", enrollment_state: "active")
course.wiki_pages.create!(title: "Page1", body: '<iframe src="https://www.youtube.com/embed/x"></iframe>')
File.write(ARGV[0], JSON.generate(course_id: course.id, pid: pseudo.id))
