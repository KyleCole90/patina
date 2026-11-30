# frozen_string_literal: true
# Twin fixtures (rails/rust) for Wave 11 CreateDiscussionEntry fallbacks parity test.
require "json"

tag = "w13ce_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  student2, sp2 = mk.call("student2")

  course = root.courses.create!(name: "CE11 #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(student2, enrollment_state: "active")

  topic = course.discussion_topics.create!(
    title: "Threaded #{side}",
    message: "<p>Welcome</p>",
    user: teacher,
    discussion_type: "threaded"
  )
  e1 = topic.discussion_entries.create!(user: teacher, message: "<p>First post</p>")

  post_first = course.discussion_topics.create!(
    title: "PostFirst #{side}",
    message: "<p>Post before viewing</p>",
    user: teacher,
    discussion_type: "threaded",
    require_initial_post: true
  )

  topic_att = Attachment.create!(
    context: course,
    user: teacher,
    display_name: "syllabus.pdf",
    filename: "syllabus.pdf",
    content_type: "application/pdf",
    file_state: "available"
  )
  with_att_topic = course.discussion_topics.create!(
    title: "WithAtt #{side}",
    message: "<p>Attached topic</p>",
    user: teacher,
    discussion_type: "threaded",
    attachment: topic_att
  )

  asgn = course.assignments.create!(
    name: "GradedDisc #{side}",
    submission_types: "discussion_topic",
    points_possible: 10,
    workflow_state: "published"
  )
  graded_topic = course.discussion_topics.create!(
    title: "Graded #{side}",
    message: "<p>Graded prompt</p>",
    user: teacher,
    discussion_type: "threaded",
    assignment: asgn
  )
  # Student2 already has a submitted discussion_topic submission (repeat post test)
  graded_topic.discussion_entries.create!(user: student2, message: "<p>Initial graded post</p>")

  student2_att = Attachment.create!(
    context: student2,
    user: student2,
    display_name: "extra.txt",
    filename: "extra.txt",
    content_type: "text/plain",
    file_state: "available"
  )

  student_att = Attachment.create!(
    context: student, user: student, display_name: "mine.txt", filename: "mine.txt",
    content_type: "text/plain", file_state: "available"
  )
  student3, sp3 = mk.call("student3")
  student4, sp4 = mk.call("student4")
  course.enroll_student(student3, enrollment_state: "active")
  course.enroll_student(student4, enrollment_state: "active")
  cat = course.group_categories.create!(name: "Set #{side}")
  grp = course.groups.create!(name: "G #{side}", group_category: cat)
  grp.add_user(student3, "accepted")
  grp.add_user(student4, "accepted")
  g_root = course.discussion_topics.build(title: "GroupGraded #{side}", message: "<p>gg</p>", user: teacher, group_category: cat)
  g_asgn = course.assignments.build(title: "GroupGraded #{side}", points_possible: 10, submission_types: "discussion_topic")
  g_asgn.saved_by = :discussion_topic
  g_root.assignment = g_asgn
  g_root.save!
  g_root.publish! unless g_root.published?
  g_root.refresh_subtopics
  g_child = g_root.child_topics.find_by(context: grp)
  student4_att = Attachment.create!(
    context: student4, user: student4, display_name: "group.txt", filename: "group.txt",
    content_type: "text/plain", file_state: "available"
  )

  Account.site_admin.enable_feature!(:discussion_checkpoints)
  ck = DiscussionTopic.create_graded_topic!(course: course, title: "Checkpointed #{side}")
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
                                                       dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
                                                       dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 2)
  ck_e1 = ck.discussion_entries.create!(user: teacher, message: "<p>teacher root</p>")

  [topic, post_first, with_att_topic, graded_topic, g_child, ck].each do |t|
    DiscussionTopic::MaterializedView.for(t)
  end

  {
    "teacher_pid" => tp.id, "teacher_id" => teacher.id,
    "student_pid" => sp.id, "student_id" => student.id,
    "student2_pid" => sp2.id, "student2_id" => student2.id,
    "student3_pid" => sp3.id, "student3_id" => student3.id,
    "student4_pid" => sp4.id, "student4_id" => student4.id,
    "student_att_id" => student_att.id, "student4_att_id" => student4_att.id,
    "g_child_id" => g_child.id, "ck_id" => ck.id, "ck_e1_id" => ck_e1.id, "ck_asgn_id" => ck.assignment_id, "g_asgn_id" => g_root.reload.assignment_id,
    "course_id" => course.id,
    "topic_id" => topic.id, "e1_id" => e1.id,
    "post_first_id" => post_first.id,
    "with_att_topic_id" => with_att_topic.id,
    "graded_topic_id" => graded_topic.id,
    "asgn_id" => asgn.id,
    "student2_att_id" => student2_att.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
