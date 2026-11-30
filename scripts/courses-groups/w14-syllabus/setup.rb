# frozen_string_literal: true
# Gate 1 fixtures for a syllabus update that also toggles the course
# summary, with syllabus_versioning on: twin courses, one per server.
# ARGV[0] "on" or "off" is the starting syllabus_course_summary;
# ARGV[1] "fresh" gives the course no versions yet.
require "json"
root = Account.default
root.enable_feature!(:syllabus_versioning)
summary = ARGV[0] != "off"
out = {}
%w[rails rust].each do |side|
  t = User.create!(name: "Syl Teacher")
  t.pseudonyms.create!(unique_id: "syl#{rand(10**9)}@example.com", account: root)
  term = nil
  if ARGV[2] == "gpterm"
    gpg = root.grading_period_groups.create!(title: "Syl GPG")
    gpg.grading_periods.create!(title: "GP", start_date: 10.days.ago, end_date: 10.days.from_now)
    term = root.enrollment_terms.create!(name: "Syl Term", grading_period_group: gpg)
  elsif ARGV[2] == "term"
    term = root.enrollment_terms.create!(name: "Syl Term")
  end
  c = Course.create!(name: "Syl", account: root, syllabus_body: "<p>old body</p>", enrollment_term: term || root.default_enrollment_term)
  c.syllabus_course_summary = summary
  c.save!
  c.offer! if ARGV.include?("offer")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(User.create!(name: "Syl Student"), enrollment_state: "active") if ARGV.include?("student")
  c.versions.delete_all if ARGV[1] == "fresh"
  out[side] = { course: c.id, teacher: t.pseudonyms.first.id }
end
puts JSON.generate(out)
