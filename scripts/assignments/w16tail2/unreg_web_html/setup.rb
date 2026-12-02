# frozen_string_literal: true
# Twin fixtures: HTML behavior for unregistered AssignmentsController routes
# (GET /assignments, GET /assignments/:id, tool_launch with LTI tool & non-tool,
#  HTML assign_peer_review, HTML publish_quizzes & unpublish_quizzes)
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_webh_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("Student One")
  s2, s2p = mk.call("Student Two")
  course = root.courses.create!(name: "UnregWebHtml", course_code: "UWH", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")

  tool = course.context_external_tools.create!(
    name: "Launch Tool",
    consumer_key: "key_#{side}",
    shared_secret: "secret_#{side}",
    url: "https://tool.example.com/launch",
    workflow_state: "anonymous"
  )
  a_tool = course.assignments.create!(
    title: "Tool Asg",
    workflow_state: "published",
    submission_types: "external_tool",
    external_tool_tag_attributes: { url: "https://tool.example.com/launch", content: tool }
  )
  a_non_tool = course.assignments.create!(title: "Plain Asg", workflow_state: "published")
  a_unpub_tool = course.assignments.create!(
    title: "Unpub Tool Asg",
    workflow_state: "unpublished",
    submission_types: "external_tool",
    external_tool_tag_attributes: { url: "https://tool.example.com/launch", content: tool }
  )
  a_pr = course.assignments.create!(title: "PR Html Asg", peer_reviews: true, workflow_state: "published")
  a_pr.find_or_create_submission(s1)
  a_pr.find_or_create_submission(s2)
  a_q = course.assignments.create!(title: "Quiz Html", workflow_state: "unpublished")

  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "tool_id" => tool.id,
    "sec_id" => course.default_section.id,
    "root_og_id" => course.root_outcome_group.id,
    "a_tool_id" => a_tool.id, "a_non_tool_id" => a_non_tool.id, "a_unpub_tool_id" => a_unpub_tool.id,
    "a_pr_id" => a_pr.id, "a_q_id" => a_q.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
