# frozen_string_literal: true
# Twin fixtures for CreateDiscussionEntry on topics in a module (wave 15).
require "json"
tag = "w15mt_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "MT #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  m1 = course.context_modules.create!(name: "M1")
  graded = course.assignments.create!(name: "Discuss!", points_possible: "5", submission_types: "discussion_topic")
  t1 = m1.add_item({ id: graded.id, type: "assignment" })
  plain = course.discussion_topics.create!(title: "Plain", message: "<p>p</p>", user: teacher)
  t2 = m1.add_item({ id: plain.id, type: "discussion_topic" })
  viewonly = course.discussion_topics.create!(title: "View", message: "<p>v</p>", user: teacher)
  t3 = m1.add_item({ id: viewonly.id, type: "discussion_topic" })
  m1.completion_requirements = { t1.id => { type: "must_contribute" }, t2.id => { type: "must_contribute" }, t3.id => { type: "must_view" } }
  m1.save!
  loose = course.assignments.create!(name: "Loose", points_possible: "5", submission_types: "discussion_topic")
  m2 = course.context_modules.create!(name: "M2")
  m2.prerequisites = "module_#{m1.id}"
  m2.save!
  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id, "student_id" => student.id,
    "course_id" => course.id, "graded_topic_id" => graded.discussion_topic.id, "plain_id" => plain.id, "view_id" => viewonly.id, "loose_topic_id" => loose.discussion_topic.id,
    "assignment_id" => graded.id, "m1_id" => m1.id, "m2_id" => m2.id, "since" => Time.now.utc.iso8601(6)
  }
end

out = { "rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u") }
# one cutoff after both twins, so neither side counts the other's setup jobs
since = Time.now.utc.iso8601(6)
out.each_value { |e| e["since"] = since }
puts JSON.generate(out)
