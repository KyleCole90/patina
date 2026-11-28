# frozen_string_literal: true
# Twin fixtures (rails/rust) for Wave 11 CreateDiscussionEntry fallbacks parity test.
require "json"

tag = "w11ce_#{Time.now.to_i}_#{rand(100_000)}"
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

  [topic, post_first, with_att_topic, graded_topic].each do |t|
    DiscussionTopic::MaterializedView.for(t)
  end

  {
    "teacher_pid" => tp.id, "teacher_id" => teacher.id,
    "student_pid" => sp.id, "student_id" => student.id,
    "student2_pid" => sp2.id, "student2_id" => student2.id,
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
