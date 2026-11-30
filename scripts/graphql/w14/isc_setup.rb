# frozen_string_literal: true
# Twin fixtures for CreateInboxSubmissionComment (wave 14).
require "json"
tag = "w14isc_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, sp1 = mk.call("s1")
  s2, sp2 = mk.call("s2")
  outsider, op = mk.call("outsider")
  course = root.courses.create!(name: "ISC #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  a = course.assignments.create!(title: "asg #{side}", points_possible: 14.2, submission_types: "online_text_entry")
  sub = a.grade_student(s1, { grade: "12", grader: teacher }).first
  sub.workflow_state = "submitted"
  sub.submission_comments.create!(comment: "c1", author: teacher)
  sub.submission_comments.create!(comment: "c2", author: s1)
  sub.save!
  manual = course.assignments.create!(title: "manual #{side}", points_possible: 10, submission_types: "online_text_entry")
  manual.post_policy.update!(post_manually: true)
  msub = manual.grade_student(s2, { grade: "5", grader: teacher }).first
  msub.submission_comments.create!(comment: "m1", author: s2)
  {
    "teacher_pid" => tp.id, "s1_pid" => sp1.id, "s2_pid" => sp2.id, "outsider_pid" => op.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "asg_id" => a.id, "sub_id" => sub.id, "manual_sub_id" => msub.id,
    "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
