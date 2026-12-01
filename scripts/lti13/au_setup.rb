# Seeds canvas_test_$SLOT for gate 1 of the assignment update ports: an LTI 1.3
# tool's resource link and line item follow the update, and an external tool
# drops peer reviews. Each case gets one assignment per server.
require "json"
tag = SecureRandom.hex(4)
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "au_#{key}_#{tag}@example.com", account: Account.default)
  u
end
out = {}
%w[rails rust].each do |side|
teacher = mk.call("AU Teacher", "t#{side}")
student = mk.call("AU Student", "s#{side}")
course = Account.default.courses.create!(name: "AU #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enable_feature!(:peer_review_allocation_and_grading)
tool13 = course.context_external_tools.create!(name: "LTI Test Tool", consumer_key: "key", shared_secret: "secret", use_1_3: true,
                                               developer_key: DeveloperKey.create!, tool_id: "LTI Test Tool", url: "http://lti13testtool.docker/launch")
# the peer review case has its own course: a 1.3 tool in context sends the url lookup to Rails
pr_course = Account.default.courses.create!(name: "AU PR #{tag}", workflow_state: "available")
pr_course.enroll_teacher(teacher, enrollment_state: "active")
pr_course.enable_feature!(:peer_review_allocation_and_grading)
pr_course.context_external_tools.create!(url: "http://www.example.com/tool", domain: "example.com", shared_secret: "s", consumer_key: "k", name: "Tool 11")
custom = { "lti_assignment_id" => "$com.instructure.Assignment.lti.id" }
a13 = lambda do |title, with_custom|
  opts = { title:, submission_types: "external_tool", points_possible: 10, workflow_state: "unpublished",
           external_tool_tag: ContentTag.new(url: tool13.url, content: tool13) }
  opts[:lti_resource_link_custom_params] = custom if with_custom
  course.assignments.create!(opts)
end
pr = lambda do
  a = pr_course.assignments.create!(name: "PR #{tag}", points_possible: 10, submission_types: "online_text_entry", peer_reviews: true, peer_review_count: 3)
  PeerReview::PeerReviewCreatorService.call(parent_assignment: a, points_possible: 15, grading_type: "points")
  a
end
  a = {
    "plain" => a13.call("plain", false).id, "custom" => a13.call("custom params", true).id,
    "points" => a13.call("custom params", true).id, "retitle" => a13.call("retitle", true).id,
    "refused" => a13.call("refused", false).id, "pr" => pr.call.id,
  }
  out[side] = { course: course.id, course_pr: pr_course.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, tool13: tool13.id, a: }
end
puts JSON.generate(out)
