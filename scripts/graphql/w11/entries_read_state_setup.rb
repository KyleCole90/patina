# frozen_string_literal: true
# Twin fixture setup for Wave 11 UpdateDiscussionEntriesReadState (multi-id) Gate 1.
require "json"

def build_env(tag)
  root = Account.default
  course = Course.create!(name: "W11 ReadState #{tag}", account: root, workflow_state: "available")
  teacher = User.create!(name: "W11 RS Teacher #{tag}", short_name: "RS Teacher")
  student = User.create!(name: "W11 RS Student #{tag}", short_name: "RS Student")
  outsider = User.create!(name: "W11 RS Outsider #{tag}", short_name: "RS Outsider")
  tp = teacher.pseudonyms.create!(unique_id: "w11_rs_t_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  sp = student.pseudonyms.create!(unique_id: "w11_rs_s_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  op = outsider.pseudonyms.create!(unique_id: "w11_rs_o_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  course.enroll_teacher(teacher).accept!
  course.enroll_student(student).accept!

  topic = course.discussion_topics.create!(
    title: "RS Topic",
    message: "<p>Topic</p>",
    user: teacher,
    discussion_type: "threaded",
    workflow_state: "active"
  )
  e1 = topic.discussion_entries.create!(user: teacher, message: "<p>Entry 1</p>")
  e2 = topic.discussion_entries.create!(user: teacher, message: "<p>Entry 2</p>", parent_id: e1.id, root_entry_id: e1.id)
  e3 = topic.discussion_entries.create!(user: teacher, message: "<p>Entry 3</p>", parent_id: e1.id, root_entry_id: e1.id)
  # Ensure student has unread entries
  DiscussionEntryParticipant.where(discussion_entry_id: [e1.id, e2.id, e3.id], user_id: student.id).delete_all
  DiscussionTopicParticipant.where(discussion_topic_id: topic.id, user_id: student.id).delete_all

  {
    course_id: course.id,
    topic_id: topic.id,
    teacher_id: teacher.id,
    student_id: student.id,
    outsider_id: outsider.id,
    teacher_pid: tp.id,
    student_pid: sp.id,
    outsider_pid: op.id,
    e1_id: e1.id,
    e2_id: e2.id,
    e3_id: e3.id
  }
end

puts JSON.generate({ rails: build_env("rails"), rust: build_env("rust") })
