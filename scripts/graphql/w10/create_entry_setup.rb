# frozen_string_literal: true
# Twin fixtures (rails/rust) for Wave 10 CreateDiscussionEntry parity test.
require "json"

tag = "w10ce_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  outsider, op = mk.call("outsider")

  course = root.courses.create!(name: "CE #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")

  course_no_att = root.courses.create!(
    name: "CE NoAtt #{side}",
    workflow_state: "available",
    allow_student_forum_attachments: false
  )
  course_no_att.enroll_teacher(teacher, enrollment_state: "active")
  course_no_att.enroll_student(student, enrollment_state: "active")

  topic = course.discussion_topics.create!(
    title: "Threaded #{side}",
    message: "<p>Welcome</p>",
    user: teacher,
    discussion_type: "threaded"
  )
  e1 = topic.discussion_entries.create!(user: teacher, message: "<p>First post</p>")

  locked_topic = course.discussion_topics.create!(
    title: "Locked #{side}",
    message: "<p>Closed</p>",
    user: teacher,
    discussion_type: "threaded",
    locked: true
  )

  anon_topic = course.discussion_topics.create!(
    title: "Anon #{side}",
    message: "<p>Partial</p>",
    user: teacher,
    discussion_type: "threaded",
    anonymous_state: "partial_anonymity"
  )

  no_att_topic = course_no_att.discussion_topics.create!(
    title: "NoAtt #{side}",
    message: "<p>No attach</p>",
    user: teacher,
    discussion_type: "threaded"
  )

  not_threaded = course.discussion_topics.create!(
    title: "NotThreaded #{side}",
    message: "<p>Flat-ish</p>",
    user: teacher,
    discussion_type: "not_threaded"
  )
  nt_e1 = not_threaded.discussion_entries.create!(user: teacher, message: "<p>NT root</p>")

  # Student-owned attachment
  att = Attachment.create!(
    context: student,
    user: student,
    display_name: "note.txt",
    filename: "note.txt",
    content_type: "text/plain",
    file_state: "available"
  )

  # Ensure materialized views exist for all topics
  [topic, locked_topic, anon_topic, no_att_topic, not_threaded].each do |t|
    DiscussionTopic::MaterializedView.for(t)
  end

  {
    "teacher_pid" => tp.id, "teacher_id" => teacher.id,
    "student_pid" => sp.id, "student_id" => student.id,
    "outsider_pid" => op.id, "outsider_id" => outsider.id,
    "course_id" => course.id,
    "topic_id" => topic.id, "e1_id" => e1.id,
    "locked_topic_id" => locked_topic.id,
    "anon_topic_id" => anon_topic.id,
    "no_att_topic_id" => no_att_topic.id,
    "not_threaded_id" => not_threaded.id, "nt_e1_id" => nt_e1.id,
    "att_id" => att.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
