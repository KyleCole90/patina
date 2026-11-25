# frozen_string_literal: true
# Blueprint fixtures for the master_course_status parity gate: a master course
# (restricted + unrestricted assignment, a graded topic) and a synced child.
require "json"

account = Account.default
def user_with_login(account, name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(account:, unique_id: "bp_#{u.id}_#{rand(100_000)}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

master = account.courses.create!(name: "BP Master", workflow_state: "available")
child = account.courses.create!(name: "BP Child", workflow_state: "available")
plain = account.courses.create!(name: "BP Plain", workflow_state: "available")
teacher, tp = user_with_login(account, "BP Teacher")
student, sp = user_with_login(account, "BP Student")
ta, tap = user_with_login(account, "BP TA")
[master, child, plain].each { |c| c.enroll_teacher(teacher, enrollment_state: "active") }
child.enroll_student(student, enrollment_state: "active")
child.enroll_ta(ta, enrollment_state: "active")

template = MasterCourses::MasterTemplate.set_as_master_course(master)
template.add_child_course!(child)

a_lock = master.assignments.create!(title: "Locked", points_possible: 5, workflow_state: "published")
a_free = master.assignments.create!(title: "Free", points_possible: 5, workflow_state: "published")
topic = master.discussion_topics.create!(title: "Graded Topic")
topic.assignment = master.assignments.build(title: "Graded Topic", points_possible: 3)
topic.save!
template.content_tag_for(a_lock).update!(restrictions: { content: true, points: true })
template.content_tag_for(a_free)
template.content_tag_for(topic).update!(restrictions: { all: true })

[a_lock, a_free].each do |a|
  child.assignments.create!(title: a.title, points_possible: 5, workflow_state: "published",
                            migration_id: template.migration_id_for(a))
end
child.assignments.create!(title: "Child Own", points_possible: 1, workflow_state: "published")
plain.assignments.create!(title: "Plain", points_possible: 1, workflow_state: "published")

puts "BP_FIXTURES=" + JSON.generate(master: master.id, child: child.id, plain: plain.id,
                                    teacher: tp.id, student: sp.id, ta: tap.id)
