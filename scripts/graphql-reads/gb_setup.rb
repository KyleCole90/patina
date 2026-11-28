# frozen_string_literal: true

# Gate 1 fixture for the gradebook queries: a course with grading periods
# (one closed), a moderated assignment with unpublished grades and comments.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 GB #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_gb_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("S1")
s2, = mk.call("S2")
course = Course.create!(name: "W12 GB #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
gpg = root.grading_period_groups.create!(title: "W12 GB GPG #{tag}")
term = root.enrollment_terms.create!(name: "W12 GB term #{tag}")
term.update!(grading_period_group: gpg)
course.update!(enrollment_term: term)
gpg.grading_periods.create!(title: "Closed", start_date: 10.weeks.ago, end_date: 6.weeks.ago, close_date: 5.weeks.ago)
gpg.grading_periods.create!(title: "Current", start_date: 2.weeks.ago, end_date: 2.weeks.from_now)
old = course.assignments.create!(title: "old", points_possible: 10, due_at: 8.weeks.ago)
cur = course.assignments.create!(title: "cur", points_possible: 10, due_at: 1.week.from_now)
cur.grade_student(s1, grade: "8", grader: teacher)
mod = course.assignments.create!(title: "moderated", points_possible: 10, moderated_grading: true, grader_count: 1,
                                 final_grader: teacher, due_at: 1.week.from_now)
sub = mod.submit_homework(s1, body: "x")
sub.submission_comments.create!(comment: "teacher note", author: teacher)
sub.submission_comments.create!(comment: "student note", author: s1)
mod.grade_student(s1, grade: "7", grader: teacher, provisional: true)
File.write(ARGV[0], JSON.generate({ course_id: course.id, s1_id: s1.id, teacher_pid: tp.id, student_pid: sp.id,
                                    mod_sub: sub.id, old: old.id }))
