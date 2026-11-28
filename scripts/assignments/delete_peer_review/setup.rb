# frozen_string_literal: true
# Twin courses for the JSON delete_peer_review: a peer-reviewed assignment with two
# assessment requests per twin.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "dpr_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "DPR Teacher", "t", tag)
s1 = mk(account, "DPR One", "s1", tag)
s2 = mk(account, "DPR Two", "s2", tag)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "DPR #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "DPR", points_possible: 5, submission_types: "online_text_entry",
                                   peer_reviews: true, workflow_state: "published")
  [s1, s2].each { |s| asg.submit_homework(s, body: "hi #{s.name}") }
  r1 = asg.assign_peer_review(s1, s2)
  r2 = asg.assign_peer_review(s2, s1)
  out[side] = { course: course.id, asg: asg.id, r1: r1.id, r2: r2.id, s1: s1.id, s2: s2.id,
                sub1: asg.submission_for_student(s1).id, sub2: asg.submission_for_student(s2).id }
end
puts "DPR_FIXTURES=" + JSON.generate(out)
