# frozen_string_literal: true
# Twin fixtures: unregistered web routes on AssignmentsController
# - GET  /assignments (assignments#index)
# - GET  /assignments/:id (assignments#show)
# - POST /courses/:course_id/assignments/:assignment_id/peer_reviews/users/:reviewer_id (assignments#assign_peer_review)
# - GET  /courses/:course_id/assignments/:assignment_id/tool_launch (assignments#tool_launch)
# - POST /courses/:course_id/assignments/publish/quiz (assignments#publish_quizzes)
# - POST /courses/:course_id/assignments/unpublish/quiz (assignments#unpublish_quizzes)
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_web_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("Student One")
  s2, s2p = mk.call("Student Two")
  course = root.courses.create!(name: "UnregWeb", course_code: "UW", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")

  a_pr = course.assignments.create!(title: "Peer Review Asg", peer_reviews: true, workflow_state: "published", points_possible: 10)
  a_pr.find_or_create_submission(s1)
  a_pr.find_or_create_submission(s2)

  a_non_tool = course.assignments.create!(title: "Regular Asg", workflow_state: "published", points_possible: 10)
  a_q1 = course.assignments.create!(title: "Quiz One", workflow_state: "unpublished", points_possible: 5)
  a_q2 = course.assignments.create!(title: "Quiz Two", workflow_state: "unpublished", points_possible: 5)
  a_q3 = course.assignments.create!(title: "Quiz Three", workflow_state: "published", points_possible: 5)

  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id, "s2_pid" => s2p.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id,
    "a_pr_id" => a_pr.id, "a_non_tool_id" => a_non_tool.id,
    "a_q1_id" => a_q1.id, "a_q2_id" => a_q2.id, "a_q3_id" => a_q3.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
