# frozen_string_literal: true
# Twin fixtures for PostAssignmentGrades / CreateAllocationRule (wave 12).
require "json"
tag = "w12pg_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, sp = mk.call("s1")
  s2, = mk.call("s2")
  s3, = mk.call("s3")
  course = root.courses.create!(name: "PG #{side}", workflow_state: "available")
  course.enable_feature!(:peer_review_allocation_and_grading)
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
  a1 = course.assignments.create!(title: "A1", points_possible: 10, submission_types: "online_text_entry")
  a1.ensure_post_policy(post_manually: true)
  a1.grade_student(s1, grade: 8, grader: teacher)
  a2 = course.assignments.create!(title: "A2", points_possible: 10, submission_types: "online_text_entry", peer_reviews: true)
  {
    "teacher_pid" => tp.id, "s1_pid" => sp.id, "s1_id" => s1.id, "s2_id" => s2.id, "s3_id" => s3.id,
    "course_id" => course.id, "a1_id" => a1.id, "a2_id" => a2.id, "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
