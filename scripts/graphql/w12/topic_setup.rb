# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionTopic (wave 12 graphql-writes).
require "json"
tag = "w12ut_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "UT #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  mkt = ->(title, **opts) { course.discussion_topics.create!(title:, message: "<p>#{title} body</p>", user: teacher, discussion_type: "threaded", **opts) }
  t1 = mkt.call("T1")
  t2 = mkt.call("T2")
  t3 = mkt.call("T3")
  t4 = mkt.call("T4")
  e = t4.discussion_entries.create!(user: student, message: "root")
  t4.discussion_entries.create!(user: teacher, message: "reply", parent_entry: e)
  t5 = course.announcements.create!(title: "A5", message: "<p>ann</p>", user: teacher)
  gc = course.group_categories.create!(name: "GC")
  t6 = mkt.call("T6")
  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id, "student_id" => student.id,
    "course_id" => course.id, "t1_id" => t1.id, "t2_id" => t2.id, "t3_id" => t3.id, "t4_id" => t4.id,
    "t5_id" => t5.id, "t6_id" => t6.id, "gc_id" => gc.id, "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
