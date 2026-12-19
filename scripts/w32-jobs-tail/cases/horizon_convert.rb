require "/gate/case_helper"
# Courses::HorizonService.convert_course_to_horizon through Progress#process_job,
# and the follow-up jobs it enqueues.
gate_case do
  account = Account.default
  account.enable_feature!(:horizon_course_setting)
  teacher = User.find(W[:teacher])
  course = Course.create!(account:, name: "Career", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.assignments.create!(title: "Career Assignment", workflow_state: "published", submission_types: "on_paper",
                             peer_reviews: true, peer_review_count: 2)
  course.groups.create!(name: "Career Group")
  topic = course.discussion_topics.build(title: "Career Topic", message: "hello", user: teacher, is_section_specific: true)
  topic.discussion_topic_section_visibilities.build(course_section: course.default_section)
  topic.save!
  course.wiki_pages.create!(title: "Career Page", body: "<p>welcome</p>")
  Delayed::Job.delete_all
  errors = Courses::HorizonService.validate_course_contents(course)
  progress = Progress.create!(context: course, user: teacher, tag: :convert_course_to_horizon)
  progress.process_job(Courses::HorizonService, :convert_course_to_horizon,
                       { run_at: Time.zone.now, priority: Delayed::HIGH_PRIORITY }, context: course, errors:)
end
