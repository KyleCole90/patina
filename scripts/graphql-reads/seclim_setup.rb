# frozen_string_literal: true

# Gate 1 fixture for section-limited roster queries (GetCourseQuery,
# Selective_Release_GetStudentsQuery), plus a provisional grader on a
# moderated assignment for GradebookSubmissionCommentsQuery.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 SL #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_sl_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
ta, tap = mk.call("TA")
lteacher, ltp = mk.call("LTeacher")
grader, gp = mk.call("Grader")
s1, = mk.call("S1")
s2, = mk.call("S2")
course = Course.create!(name: "W12 SL #{tag}", account: root, workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec 1")
sec2 = course.course_sections.create!(name: "Sec 2")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_ta(ta, enrollment_state: "active", section: sec1, limit_privileges_to_course_section: true)
course.enroll_teacher(lteacher, enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)
course.enroll_teacher(grader, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active", section: sec2)
mod = course.assignments.create!(title: "moderated", points_possible: 10, moderated_grading: true, grader_count: 2,
                                 final_grader: teacher)
sub = mod.submit_homework(s1, body: "x")
sub.submission_comments.create!(comment: "final grader note", author: teacher)
sub.submission_comments.create!(comment: "student note", author: s1)
sub.submission_comments.create!(comment: "grader note", author: grader)
File.write(ARGV[0], JSON.generate({ course_id: course.id, teacher_pid: tp.id, ta_pid: tap.id, lteacher_pid: ltp.id,
                                    grader_pid: gp.id, mod_sub: sub.id }))
