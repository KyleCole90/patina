# frozen_string_literal: true
# Twin fixture setup for Wave 11 subscribeToDiscussionTopic Gate 1.
require "json"

def build_env(tag)
  root = Account.default
  course = Course.create!(name: "W13 SubTopic #{tag}", account: root, workflow_state: "available")
  teacher = User.create!(name: "W13 ST Teacher #{tag}", short_name: "ST Teacher")
  student = User.create!(name: "W13 ST Student #{tag}", short_name: "ST Student")
  outsider = User.create!(name: "W13 ST Outsider #{tag}", short_name: "ST Outsider")
  tp = teacher.pseudonyms.create!(unique_id: "w11_st_t_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  sp = student.pseudonyms.create!(unique_id: "w11_st_s_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  op = outsider.pseudonyms.create!(unique_id: "w11_st_o_#{tag}_#{Time.now.to_i}_#{rand(9999)}", account: root)
  course.enroll_teacher(teacher).accept!
  course.enroll_student(student).accept!

  topic = course.discussion_topics.create!(
    title: "Sub Topic",
    message: "<p>Hello</p>",
    user: teacher,
    discussion_type: "threaded",
    workflow_state: "active"
  )
  held = course.discussion_topics.create!(
    title: "Held Topic", message: "<p>post first</p>", user: teacher,
    discussion_type: "threaded", workflow_state: "active", require_initial_post: true
  )
  ann = course.announcements.create!(title: "Ann", message: "<p>a</p>", user: teacher)
  {
    course_id: course.id,
    held_id: held.id,
    ann_id: ann.id,
    topic_id: topic.id,
    teacher_id: teacher.id,
    student_id: student.id,
    outsider_id: outsider.id,
    teacher_pid: tp.id,
    student_pid: sp.id,
    outsider_pid: op.id
  }
end

puts JSON.generate({ rails: build_env("rails"), rust: build_env("rust") })
