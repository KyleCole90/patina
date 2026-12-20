require "/gate/case_helper"
# cp34: blueprint sync of a checkpointed discussion to a child course with a student (blueprint_discussions_spec[1:1:1])
gate_case do
  account = Account.default; teacher = User.find(W[:teacher])
  Account.site_admin.enable_feature!(:discussion_checkpoints) rescue nil
  account.enable_feature!(:discussion_checkpoints) rescue nil
  master = Course.create!(account:, name: "BP Master", workflow_state: "available")
  master.enroll_teacher(teacher, enrollment_state: "active")
  template = MasterCourses::MasterTemplate.set_as_master_course(master)
  child = Course.create!(account:, name: "Minion", workflow_state: "available")
  template.add_child_course!(child)
  child.enroll_teacher(teacher, enrollment_state: "active")
  stu = User.create!(name: "BP Student")
  child.enroll_student(stu, enrollment_state: "active")
  disc = DiscussionTopic.create_graded_topic!(course: master, title: "From Original Checkpointed Discussion")
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: disc, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
    dates: [{ type: "everyone", due_at: Time.zone.parse("2026-12-20T12:00:00Z") }], points_possible: 5)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: disc, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
    dates: [{ type: "everyone", due_at: Time.zone.parse("2026-12-23T12:00:00Z") }], points_possible: 15, replies_required: 3)
  Delayed::Job.delete_all
  MasterCourses::MasterMigration.start_new_migration!(template, teacher)
end
