# frozen_string_literal: true
# Twin fixtures (rails/rust) for Wave 10 CreateDiscussionTopic parity test.
require "json"

tag = "w10ct_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  outsider, op = mk.call("outsider")

  course = root.courses.create!(
    name: "CT #{side}",
    workflow_state: "available",
    allow_student_anonymous_discussion_topics: true
  )
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  sec1 = course.default_section
  sec2 = course.course_sections.create!(name: "Sec 2")

  course_no_anon = root.courses.create!(
    name: "CT NoAnon #{side}",
    workflow_state: "available",
    allow_student_anonymous_discussion_topics: false
  )
  course_no_anon.enroll_teacher(teacher, enrollment_state: "active")
  course_no_anon.enroll_student(student, enrollment_state: "active")

  gc = course.group_categories.create!(name: "GC #{side}")
  group = course.groups.create!(name: "Grp #{side}", group_category: gc)
  group.add_user(student, "accepted", nil)

  t_att = Attachment.create!(
    context: teacher,
    user: teacher,
    display_name: "syllabus.txt",
    filename: "syllabus.txt",
    content_type: "text/plain",
    file_state: "available"
  )

  {
    "teacher_pid" => tp.id, "teacher_id" => teacher.id,
    "student_pid" => sp.id, "student_id" => student.id,
    "outsider_pid" => op.id, "outsider_id" => outsider.id,
    "course_id" => course.id,
    "course_no_anon_id" => course_no_anon.id,
    "sec1_id" => sec1.id, "sec2_id" => sec2.id,
    "group_id" => group.id,
    "t_att_id" => t_att.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
