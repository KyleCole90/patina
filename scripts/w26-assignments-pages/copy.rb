course.enable_feature!(:peer_review_allocation_and_grading)
pr = course.assignments.create!(title: "Peer child", points_possible: 10, peer_reviews: true, peer_review_count: 2,
                               submission_types: "online_text_entry", workflow_state: "published")
PeerReview::PeerReviewCreatorService.call(parent_assignment: pr, points_possible: 4, grading_type: "points",
                                         due_at: Time.utc(2027, 5, 7, 12))
out[:pr] = pr.id
source = course.assignments.create!(title: "Source", points_possible: 10, submission_types: "online_text_entry")
out[:source] = source.id
detector = course.assignments.create!(title: "Detector", points_possible: 10, submission_types: "online_text_entry")
AssignmentConfigurationToolLookup.create!(assignment: detector, tool: tool)
out[:detector] = detector.id
failed = course.assignments.create!(title: "Failed", points_possible: 10, submission_types: "online_text_entry")
failed.update_columns(migration_id: "mastercourse_123", workflow_state: "failed_to_duplicate")
out[:failed] = failed.id
topic = course.assignments.create!(title: "Topic", points_possible: 5, submission_types: "discussion_topic")
topic.discussion_topic.update!(message: "Discuss", user: users["teach"])
out[:discussion] = topic.id
course.update!(conditional_release: true)
page_assignment = course.assignments.create!(title: "Page", grading_type: "not_graded", submission_types: "wiki_page")
course.wiki_pages.create!(title: "Page", assignment: page_assignment) unless page_assignment.wiki_page
out[:wiki] = page_assignment.id
quiz_tool = course.context_external_tools.create!(name: "New quiz", consumer_key: "quizzes", shared_secret: "gate",
  tool_id: "Quizzes 2", url: "https://quiz.example.com/launch")
out[:quiz] = tool_asg(course, quiz_tool, "Quiz assignment").id
root.enable_feature!(:lti_asset_processor)
essay = course.assignments.create!(title: "Document", submission_types: "online_upload")
essay.lti_asset_processors.create!(context_external_tool: tool, title: "Processor", url: "https://tool.example.com/process")
out[:essay] = essay.id

child = root.courses.create!(name: "Blueprint child", workflow_state: "available")
child.enroll_teacher(users["teach"], enrollment_state: "active")
out[:child] = child.id
copy = tool_asg(child, quiz_tool, "Failed quiz")
child.context_modules.create!(name: "Tasks").add_item(type: "assignment", id: copy.id)
copy.update_columns(workflow_state: "failed_to_duplicate", duplicate_of_id: out[:quiz], migration_id: "mastercourse_345")
copy.external_tool_tag.update_columns(migration_id: "mastercourse_678")
out[:failed_quiz] = copy.id
subscription = MasterCourses::MasterTemplate.set_as_master_course(course).add_child_course!(child)
[copy, copy.external_tool_tag].each do |object|
  MasterCourses::ChildContentTag.create!(child_subscription: subscription, content: object, downstream_changes: ["title"])
end
positioned = course.assignments.create!(title: "Positioned", grading_type: "not_graded", submission_types: "wiki_page")
course.wiki_pages.create!(title: "Positioned", assignment: positioned) unless positioned.wiki_page
positioned.update_columns(assignment_group_id: source.assignment_group_id, position: 33)
out[:positioned] = positioned.id
puts out.to_json
