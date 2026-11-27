# frozen_string_literal: true
# Twin fixtures for the outcome management mutations (wave 12 graphql-writes).
require "json"

tag = "w12oc_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  admin, ap = mk.call("admin")

  sub = root.sub_accounts.create!(name: "OC sub #{side}")
  sub.account_users.create!(user: admin)
  course = sub.courses.create!(name: "OC #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")

  croot = course.root_outcome_group
  g1 = croot.child_outcome_groups.create!(title: "G1", context: course)
  g2 = croot.child_outcome_groups.create!(title: "G2", context: course)
  mko = lambda do |ctx, group, title, crit|
    o = ctx.created_learning_outcomes.new(title:, description: "<p>#{title} desc</p>")
    o.rubric_criterion = crit if crit
    o.save!
    [o, group.add_outcome(o)]
  end
  crit = { mastery_points: 3, ratings: [{ description: "Great", points: 5 }, { description: "OK", points: 3 }, { description: "Bad", points: 0 }] }
  o1, l1 = mko.call(course, g1, "O1", crit)
  o2, l2 = mko.call(course, g1, "O2", nil)
  o3, l3 = mko.call(course, g1, "O3", crit)
  o4, l4 = mko.call(course, g1, "O4", nil)
  o5, l5 = mko.call(course, g1, "O5", crit)
  o6, l6 = mko.call(course, g1, "O6", crit)
  o7, l7 = mko.call(course, g1, "O7", nil)
  o8, l8 = mko.call(course, g2, "O8", crit)
  l8b = g1.add_outcome(o8)
  o9, l9 = mko.call(course, g1, "O9", crit)
  OutcomeFriendlyDescription.create!(context: course, learning_outcome: o9, description: "old FD")
  o10, = mko.call(course, g1, "O10", crit)
  OutcomeFriendlyDescription.create!(context: course, learning_outcome: o10, description: "FD 10")

  aroot = sub.root_outcome_group
  ag = aroot.child_outcome_groups.create!(title: "AG", context: sub)
  ao1, = mko.call(sub, ag, "AO1", crit)
  ao2, al2 = mko.call(sub, ag, "AO2", crit)

  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "admin_pid" => ap.id,
    "course_id" => course.id, "sub_id" => sub.id,
    "g1_id" => g1.id, "g2_id" => g2.id, "croot_id" => croot.id, "ag_id" => ag.id,
    "o1_id" => o1.id, "o2_id" => o2.id, "o3_id" => o3.id, "o4_id" => o4.id, "o5_id" => o5.id,
    "o6_id" => o6.id, "o7_id" => o7.id, "o8_id" => o8.id, "o9_id" => o9.id, "o10_id" => o10.id,
    "ao1_id" => ao1.id, "ao2_id" => ao2.id,
    "l1_id" => l1.id, "l2_id" => l2.id, "l3_id" => l3.id, "l4_id" => l4.id, "l5_id" => l5.id,
    "l6_id" => l6.id, "l7_id" => l7.id, "l8_id" => l8.id, "l8b_id" => l8b.id, "l9_id" => l9.id,
    "al2_id" => al2.id,
    "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
