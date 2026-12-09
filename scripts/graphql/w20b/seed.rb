# frozen_string_literal: true
# graphql-b (wave 20) gate 1 fixtures on top of exec/setup.rb's gx_<slot>.json:
# a section-limited TA, an observer, a viewer who shares only another course,
# differentiation tags, conversations and a topic with entries.
require "json"
gx = JSON.parse(File.read(ARGV[0]))
root = Account.find(gx["root"])
course = Course.find(gx["course"])
teacher = User.find(gx["teacher_id"])
student = User.find(gx["student_id"])
outsider = Pseudonym.find(gx["outsider_pid"]).user
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "GB #{name}", short_name: "GB #{name} short")
  [u, u.pseudonyms.create!(unique_id: "gb_#{name.downcase}_#{tag}", account: root)]
end
sec_b = course.course_sections.create!(name: "GB section B")
ta, tap = mk.call("TA")
course.enroll_ta(ta, section: sec_b, enrollment_state: "active", limit_privileges_to_course_section: true)
s2, s2p = mk.call("Student2")
course.enroll_student(s2, section: sec_b, enrollment_state: "active")
obs, obsp = mk.call("Observer")
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
obs_b, = mk.call("ObserverB")
course.enroll_user(obs_b, "ObserverEnrollment", section: sec_b, enrollment_state: "active", associated_user_id: s2.id)
# the outsider teaches another course the student is in
c2 = Course.create!(name: "GB other #{tag}", account: root, workflow_state: "available")
c2.enroll_teacher(outsider, enrollment_state: "active")
c2.enroll_student(student, enrollment_state: "active")
# differentiation tags
root.settings[:allow_assign_to_differentiation_tags] = { value: true, locked: false }
root.save!
cat = course.group_categories.create!(name: "GB tag set", non_collaborative: true)
g1 = course.groups.create!(name: "GB tag set", group_category: cat, non_collaborative: true)
g1.add_user(student)
cat2 = course.group_categories.create!(name: "GB multi", non_collaborative: true)
g2 = course.groups.create!(name: "GB multi a", group_category: cat2, non_collaborative: true)
course.groups.create!(name: "GB multi b", group_category: cat2, non_collaborative: true)
g2.add_user(student)
# conversations
conv1 = Conversation.initiate([teacher, student], false)
conv1.add_message(teacher, "gb hello")
conv2 = Conversation.initiate([teacher, s2], false)
conv2.add_message(teacher, "gb to s2")
# a topic with entries
topic = course.discussion_topics.create!(title: "GB topic", message: "m", user: teacher)
topic.discussion_entries.create!(message: "gb e1", user: student)
topic.discussion_entries.create!(message: "gb e2", user: teacher)
empty_topic = course.discussion_topics.create!(title: "GB empty topic", message: "m", user: teacher)
cbi = CommentBankItem.create!(course:, user: teacher, comment: "gb bank")
File.write(ARGV[1], JSON.generate({ ta_pid: tap.id, ta_id: ta.id, s2_pid: s2p.id, s2_id: s2.id, obs_pid: obsp.id, obs_id: obs.id,
                                    c2: c2.id, sec_b: sec_b.id, conv1: conv1.id, conv2: conv2.id,
                                    topic: topic.id, empty_topic: empty_topic.id, outsider_id: outsider.id, cbi: cbi.id }))
