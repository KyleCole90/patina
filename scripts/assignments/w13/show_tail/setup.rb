# frozen_string_literal: true
# Twin courses for #show with account_level_mastery_scales, anonymous peer review
# comments on the classic student page, and #index with the Assignments tab hidden.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sht_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("SHT Teacher", "t", tag)
s1 = mk("SHT Student", "s1", tag)
s2 = mk("SHT Peer", "s2", tag)
Account.default.enable_feature!(:account_level_mastery_scales)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "SHT", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "SHT Essay", points_possible: 10, submission_types: "online_text_entry", peer_reviews: true,
                                   anonymous_peer_reviews: true, workflow_state: "published")
  sub = asg.submit_homework(s1, body: "hello", submission_type: "online_text_entry")
  c1 = sub.add_comment(author: s2, comment: "peer says hi", anonymous: true)
  c2 = sub.add_comment(author: teacher, comment: "teacher says hi", anonymous: true)
  c3 = sub.add_comment(author: s1, comment: "mine", anonymous: true)
  hidden = Account.default.courses.create!(name: "SHT Hidden", workflow_state: "available")
  hidden.enroll_student(s1, enrollment_state: "active")
  hidden.update!(tab_configuration: [{ id: Course::TAB_ASSIGNMENTS, hidden: true }])
  out[side] = { course: course.id, rog: course.root_outcome_group.id, dsec: course.default_section.id, asg: asg.id, hidden: hidden.id, group: asg.assignment_group_id, teacher: teacher.pseudonym.id,
                student: s1.pseudonym.id, peer: s2.pseudonym.id, teacher_user: teacher.id, s1_user: s1.id, s2_user: s2.id, sub: sub.id, psub: asg.submissions.find_by(user: s2).id, c1: c1.id, c2: c2.id, c3: c3.id }
end
puts "FIXTURES=" + JSON.generate(out)
