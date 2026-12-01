# frozen_string_literal: true
# Wave 16 gate 1 for GetStudentAssignment(WithReviewerSubmission): a reviewer
# with several assigned assessments, and an anonymous peer review assignment
# (assignments_index_peer_review_spec).
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16 PR #{name}")
  [u, u.pseudonyms.create!(unique_id: "w16_pr_#{name.downcase}_#{tag}", account: root)]
end
teacher, = mk.call("Teacher")
s1, p1 = mk.call("Student1")
s2, = mk.call("Student2")
s3, = mk.call("Student3")
course = Course.create!(name: "W16 PR #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
mka = lambda do |title, anon|
  a = course.assignments.create!(title:, points_possible: 10, submission_types: "online_text_entry",
                                 peer_reviews: true, automatic_peer_reviews: false, anonymous_peer_reviews: anon)
  a.assign_peer_review(s1, s2)
  a.assign_peer_review(s1, s3)
  a.assign_peer_review(s3, s1)
  [s1, s2, s3].each { |s| a.submit_homework(s, body: "#{s.name} attempt", submission_type: "online_text_entry") unless title == "unsub" && s == s1 }
  a
end
unsub = mka.call("unsub", false)
plain = mka.call("plain", false)
anon = mka.call("anon", true)
sub = ->(a, u) { a.submissions.find_by(user: u).id }
File.write(ARGV[0], JSON.generate({ plain: plain.id, anon: anon.id, s1_pid: p1.id,
                                    plain_s1: sub.call(plain, s1), plain_s2: sub.call(plain, s2), plain_s3: sub.call(plain, s3),
                                    anon_s1: sub.call(anon, s1), anon_s2: sub.call(anon, s2), anon_s3: sub.call(anon, s3),
                                    unsub: unsub.id, unsub_s1: sub.call(unsub, s1), unsub_s2: sub.call(unsub, s2), unsub_s3: sub.call(unsub, s3) }))
