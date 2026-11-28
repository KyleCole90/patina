# frozen_string_literal: true

# Gate 1 fixture for GetDiscussionQuery student overrides and message user
# content: a graded topic with a section override and an ADHOC override, and
# a topic whose message has a link and a course file.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 DQ #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_dq_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, p1 = mk.call("S1")
s2, p2 = mk.call("S2")
s3, p3 = mk.call("S3")
course = Course.create!(name: "W12 DQ #{tag}", account: root, workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec 1")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active")
course.enroll_student(s3, enrollment_state: "active")
a = course.assignments.create!(title: "Graded topic", points_possible: 10, submission_types: "discussion_topic",
                               due_at: 3.days.from_now.change(usec: 0))
topic = course.discussion_topics.create!(title: "Graded topic", message: "<p>graded</p>", assignment: a, user: teacher)
o1 = a.assignment_overrides.create!(set: sec1, due_at: 5.days.from_now.change(usec: 0), due_at_overridden: true)
o2 = a.assignment_overrides.build(title: "adhoc", due_at: 7.days.from_now.change(usec: 0), due_at_overridden: true,
                                  lock_at: 8.days.from_now.change(usec: 0), lock_at_overridden: true)
o2.assignment_override_students.build(user: s2)
o2.save!
file = course.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "w12.txt", display_name: "w12.txt")
rich = course.discussion_topics.create!(title: "Rich", user: teacher,
                                        message: %(<p>See <a href="http://example.com/x">x</a> and <a href="/courses/#{course.id}/files/#{file.id}/download">file</a></p>))
File.write(ARGV[0], JSON.generate({ topic: topic.id, rich: rich.id, teacher_pid: tp.id, s1_pid: p1.id, s2_pid: p2.id, s3_pid: p3.id }))
