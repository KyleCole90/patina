# frozen_string_literal: true

require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

(Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES + [Quizzes::QuizSubmissionEvent]).each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end
[Quizzes::QuizSubmissionEventPartitioner, SimplyVersioned::Partitioner].each(&:process)

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: defined?(ROOT_TZ) ? ROOT_TZ : "UTC")
Account.site_admin.enable_feature!(:disallow_threaded_replies_manage)
root.enable_feature!(:allow_attachment_association_creation)
root.enable_feature!(:file_association_access)
root.enable_feature!(:youtube_overlay)
Account.clear_special_account_cache!(force: true)


def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

root.enable_feature!(:discussion_summary)
root.enable_feature!(:discussion_checkpoints)
root.enable_feature!(:a11y_checker_ga1)
Account.clear_special_account_cache!(force: true)

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")

ids = {}
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", course_code: "C1", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |u| course.enroll_student(u, enrollment_state: "active") }
  ids[:course] = course.id
  graded = lambda do |title, points: 10|
    a = course.assignments.create!(title:, points_possible: points, submission_types: "discussion_topic", workflow_state: "published")
    t = a.reload.discussion_topic
    t.update!(user: teacher, message: "<p>g</p>", workflow_state: "active")
    [t, a]
  end
  # plain graded topic, in a module, with an outcome alignment tag
  t, a = graded.call("Graded Plain")
  mod = course.context_modules.create!(name: "M1")
  mod.add_item(type: "discussion_topic", id: t.id)
  outcome = course.created_learning_outcomes.create!(short_description: "O1")
  course.root_outcome_group.add_outcome(outcome)
  outcome.align(t, course)
  t.discussion_entries.create!(message: "<p>e</p>", user: s1)
  ids[:graded] = t.id
  # graded topic with a grading rubric
  t, a = graded.call("Graded Rubric", points: 5)
  rubric = course.rubrics.create!(title: "R1", user: teacher, data: [{ points: 5, description: "c1", id: "c1", ratings: [{ points: 5, description: "Full", id: "r1" }, { points: 0, description: "None", id: "r2" }] }])
  rubric.associate_with(a, course, purpose: "grading", use_for_grading: true)
  ids[:graded_rubric] = t.id
  # assignment shared with a quiz
  t, a = graded.call("Graded Quiz")
  ids[:graded_quiz] = t.id
  # graded topic whose student entries submitted
  t, a = graded.call("Graded Entries")
  e1 = t.discussion_entries.create!(message: "<p>one</p>", user: s1)
  t.discussion_entries.create!(message: "<p>two</p>", user: s1)
  ids[:ge_topic] = t.id
  ids[:ge_entry] = e1.id
  # checkpointed topic
  ct = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed", user: teacher)
  ct.update!(reply_to_entry_required_count: 2)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC, dates: [], points_possible: 5)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY, dates: [], points_possible: 5, replies_required: 2)
  ct.reload
  root_e = ct.discussion_entries.create!(message: "<p>top</p>", user: s1)
  other = ct.discussion_entries.create!(message: "<p>other</p>", user: s2)
  r1 = ct.discussion_entries.create!(message: "<p>r1</p>", user: s1, parent_entry: other)
  ct.discussion_entries.create!(message: "<p>r2</p>", user: s1, parent_entry: other)
  ids[:cp_topic] = ct.id
  ids[:cp_root] = root_e.id
  ids[:cp_reply] = r1.id
  course.enable_feature!(:enhanced_rubrics)
  fresh = DiscussionTopic.create_graded_topic!(course:, title: "Fresh", user: teacher)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: fresh, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC, dates: [], points_possible: 5)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: fresh, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY, dates: [], points_possible: 5, replies_required: 2)
  fresh.reload
  first = fresh.discussion_entries.create!(message: "first", user: s2)
  fresh.discussion_entries.create!(message: "reply", user: s1, parent_entry: first)
  ids[:fresh] = fresh.id
  ids[:first] = first.id
  cat = course.group_categories.create!(name: "Groups")
  group = course.groups.create!(name: "Team", group_category: cat)
  group.add_user(s1)
  gt, ga = graded.call("Group topic")
  gt.update!(group_category: cat)
  gt.reload
  ids[:category] = cat.id
  ids[:group] = group.id
  ids[:group_root] = gt.id
  ids[:child] = gt.child_topics.find_by!(context: group).id
  ids[:plain] = course.discussion_topics.create!(title: "Plain", message: "<p>p</p>", user: teacher, workflow_state: "active").id
  orphan = group.discussion_topics.create!(title: "Standalone", user: teacher, message: "<p>group</p>")
  orphan.update_column(:assignment_id, course.assignments.create!(title: "Standalone", points_possible: 10).id)
  ids[:standalone] = orphan.id
  observer, observer_p = make_user(root, "Observer")
  ids[:observer_p] = observer_p.id
  [s1, s2].each do |student|
    course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id, allow_multiple_enrollments: true)
  end
  differentiated, assignment = graded.call("Overrides")
  [s2, s1].each do |student|
    override = assignment.assignment_overrides.create!(title: student.name, set_type: "ADHOC", due_at: 1.week.from_now, due_at_overridden: true)
    override.assignment_override_students.create!(user: student)
  end
  ids[:differentiated] = differentiated.id
  ids[:section] = course.default_section.id
  k5 = root.sub_accounts.create!(name: "Elementary")
  K5::EnablementService.new(k5).set_k5_settings(true, true)
  k5.save!
  subject = k5.courses.create!(name: "Reading", workflow_state: "available")
  # Keep the ordinary course and group users on the classic shell.
  subject_teacher, subject_p = make_user(root, "Reading Teacher")
  subject_student, student_p = make_user(root, "Reading Student")
  ids[:subject_teacher_p] = subject_p.id
  ids[:subject_student_p] = student_p.id
  subject.enroll_teacher(subject_teacher, enrollment_state: "active")
  subject.enroll_student(subject_student, enrollment_state: "active")
  subject.announcements.create!(title: "New reading", message: %(<p><a href="/courses/#{subject.id}/files/987654">Reading</a></p>), user: subject_teacher)
  ids[:subject] = subject.id
  ids[:public] = root.courses.create!(name: "Public", workflow_state: "available", is_public: true).id
  ids[:public_topic] = Course.find(ids[:public]).discussion_topics.create!(title: "Public discussion", message: "hello", user: teacher, workflow_state: "active").id
  ids[:public_ann] = Course.find(ids[:public]).announcements.create!(title: "Public announcement", message: "hello", user: teacher).id
  if ENV["W26_DISCUSSION_SET"] == "extra"
    file = Attachment.create!(context: course, uploaded_data: StringIO.new("notes"), filename: "notes.txt")
    ids[:file] = file.id
    ids[:with_file] = course.discussion_topics.create!(title: "Files", message: "notes", user: teacher, attachment: file).id
    draft, a = graded.call("Publish draft")
    draft.update!(workflow_state: "unpublished")
    ids[:draft] = draft.id
    due, a = graded.call("Future due")
    a.update!(due_at: 1.week.from_now)
    ids[:due] = due.id
    restore, a = graded.call("Restore")
    restore.update!(assignment: nil)
    a.update_column(:workflow_state, "deleted")
    ids[:restore] = restore.id
    {"New Discussion Topic" => "Discussion", "New Announcement" => "Announcement", "Announcement Created By You" => "Announcement Created By You"}.each do |name, category|
      n = Notification.create!(name:, category:, delay_for: 0)
      NotificationPolicy.create!(communication_channel: s1.communication_channels.first, notification: n, frequency: "immediately")
    end
  end
end
puts ids.merge(
  root: root.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id, outsider: outsider.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
).to_json
