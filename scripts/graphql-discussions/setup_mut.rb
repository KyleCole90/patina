# frozen_string_literal: true
# Seeds twin fixtures (A for Rails, B for Rust) for graphql-discussions mutation & Batch 4 parity tests.

require "json"

tag = "gqldisc_mut_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user(root, name, email)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

def make_twin(root, tag, suffix)
  teacher, teacher_p = make_user(root, "Mut Teacher", "#{tag}_teacher_#{suffix}@example.com")
  student, student_p = make_user(root, "Mut Student", "#{tag}_student_#{suffix}@example.com")
  outsider, outsider_p = make_user(root, "Mut Outsider", "#{tag}_outsider_#{suffix}@example.com")

  course = root.courses.create!(name: "Mut Course", workflow_state: "available")
  course.enable_feature!(:restore_discussion_entry)
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")

  topic = course.discussion_topics.create!(
    title: "Editable Discussion",
    message: "<p>Initial topic message</p>",
    user: teacher,
    discussion_type: "threaded",
    allow_rating: true,
    workflow_state: "active"
  )
  e1 = topic.discussion_entries.create!(user: teacher, message: "<p>Teacher entry</p>")
  e2 = topic.discussion_entries.create!(user: student, message: "<p>Student entry</p>")
  e_del = topic.discussion_entries.create!(user: teacher, message: "<p>To restore</p>")
  e_del.destroy

  locked_topic = course.discussion_topics.create!(
    title: "Locked Discussion",
    message: "<p>Closed for replies</p>",
    user: teacher,
    locked: true,
    workflow_state: "active"
  )
  locked_topic.discussion_entries.create!(user: teacher, message: "<p>Visible even when locked</p>")

  ann = course.announcements.create!(
    title: "Mut Announcement",
    message: "<p>Read me</p>",
    user: teacher
  )

  not_threaded_topic = course.discussion_topics.create!(
    title: "Flat Discussion",
    message: "<p>No threading</p>",
    user: teacher,
    discussion_type: "not_threaded",
    workflow_state: "active"
  )
  e_flat = not_threaded_topic.discussion_entries.create!(user: teacher, message: "<p>Flat entry</p>")

  {
    teacher_id: teacher.id,
    teacher_pid: teacher_p.id,
    student_id: student.id,
    student_pid: student_p.id,
    outsider_id: outsider.id,
    outsider_pid: outsider_p.id,
    course_id: course.id,
    topic_id: topic.id,
    locked_topic_id: locked_topic.id,
    not_threaded_topic_id: not_threaded_topic.id,
    ann_id: ann.id,
    e1_id: e1.id,
    e2_id: e2.id,
    e_del_id: e_del.id,
    e_flat_id: e_flat.id,
  }
end

puts JSON.pretty_generate(
  rails: make_twin(root, tag, "rails"),
  rust: make_twin(root, tag, "rust")
)
