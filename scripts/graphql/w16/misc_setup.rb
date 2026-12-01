# frozen_string_literal: true
# Wave 16 gate 1 for SpeedGraderLegacy_CommentBankItemsCount (another user)
# and GetMentionableUsers.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16 MI #{name}", short_name: (name == "S2") ? nil : "mi #{name}")
  [u, u.pseudonyms.create!(unique_id: "w16_mi_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("S1")
s2, = mk.call("S2")
outsider, op = mk.call("Outsider")
course = Course.create!(name: "W16 MI #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
teacher.comment_bank_items.create!(course:, comment: "nice")
big = Course.create!(name: "W16 MI big #{tag}", account: root, workflow_state: "available")
big.enroll_teacher(teacher, enrollment_state: "active")
(1..22).each { |i| big.enroll_student(mk.call("B#{i}")[0], enrollment_state: "active") }
topic = course.discussion_topics.create!(title: "plain", message: "x", user: teacher)
anon = course.discussion_topics.create!(title: "anon", message: "x", user: teacher, anonymous_state: "full_anonymity")
graded = course.assignments.create!(title: "graded", submission_types: "discussion_topic").discussion_topic
big_topic = big.discussion_topics.create!(title: "big", message: "x", user: teacher)
File.write(ARGV[0], JSON.generate({ teacher_pid: tp.id, s1_pid: sp.id, outsider_pid: op.id, teacher_id: teacher.id,
                                    s1_id: s1.id, s2_id: s2.id, outsider_id: outsider.id,
                                    topic: topic.id, anon: anon.id, graded: graded.id, big: big_topic.id }))
