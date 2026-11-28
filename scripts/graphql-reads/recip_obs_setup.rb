# frozen_string_literal: true

# Gate 1 fixture for GetRecipientsObservers: a teacher, two students each with
# an observer, and an unobserved student.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 RO #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_ro_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("Alpha Student")
s2, = mk.call("Beta Student")
s3, = mk.call("Gamma Student")
o1, = mk.call("Alpha Observer")
o2, = mk.call("Beta Observer")
course = Course.create!(name: "W12 RO #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
course.enroll_user(o1, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
course.enroll_user(o2, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s2.id)
File.write(ARGV[0], JSON.generate({ course_id: course.id, teacher_id: teacher.id, teacher_pid: tp.id,
                                    student_id: s1.id, student_pid: sp.id, s3_id: s3.id }))
