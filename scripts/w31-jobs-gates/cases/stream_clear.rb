require "/gate/case_helper"
gate_case do
  course = Course.find(W[:course])
  topic = DiscussionTopic.find(W[:topic]); ann = Announcement.find(W[:ann])
  # make s2's section-only: topic visible to Section B only, then clear
  topic.update_columns(is_section_specific: true)
  DiscussionTopicSectionVisibility.create!(discussion_topic: topic, course_section: CourseSection.find(W[:sec2]), workflow_state: "active")
  ann.update_columns(is_section_specific: true)
  DiscussionTopicSectionVisibility.create!(discussion_topic: ann, course_section: CourseSection.find(W[:sec2]), workflow_state: "active")
  topic.delay.partially_clear_stream_items(section_specific: true)
  ann.delay.partially_clear_stream_items(locked_by_module: true)
  topic.delay.clear_invalid_stream_items
  ann.delay.clear_invalid_stream_items
end
