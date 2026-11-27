# frozen_string_literal: true

# Gate 1 fixture for GetAssignments (grade summary): student, observer,
# teacher, outsider; grading periods, manual posting, hidden/draft comments,
# a custom status, a grading standard and module items.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 GA #{name}", short_name: "GA #{name}")
  p = u.pseudonyms.create!(unique_id: "w12_ga_#{name.downcase}_#{tag}", account: root)
  [u, p]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
observer, obp = mk.call("Observer")
outsider, op = mk.call("Outsider")
other, = mk.call("Other")

course = Course.create!(name: "W12 GetAssignments #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

gpg = root.grading_period_groups.create!(title: "W12 GPG #{tag}")
term = root.enrollment_terms.create!(name: "W12 term #{tag}")
term.update!(grading_period_group: gpg)
course.update!(enrollment_term: term)
past = gpg.grading_periods.create!(title: "Past", start_date: 8.weeks.ago, end_date: 4.weeks.ago, close_date: 4.weeks.from_now)
current = gpg.grading_periods.create!(title: "Current", start_date: 2.weeks.ago, end_date: 2.weeks.from_now)

ag1 = course.assignment_groups.create!(name: "Homework", group_weight: 40.0, position: 1)
ag2 = course.assignment_groups.create!(name: "Exams", group_weight: 60.0, position: 2)
gs = course.grading_standards.create!(title: "Win/Lose", data: [["Winner", 0.94], ["Loser", 0]])

a1 = course.assignments.create!(title: "HW 1", assignment_group: ag1, submission_types: "online_text_entry",
                                points_possible: 10, due_at: 1.week.from_now.change(usec: 0), allowed_attempts: 3)
a2 = course.assignments.create!(title: "Exam 1", assignment_group: ag2, submission_types: "online_text_entry",
                                points_possible: 100, omit_from_final_grade: true, due_at: 6.weeks.ago.change(usec: 0))
a3 = course.assignments.create!(title: "Std graded", assignment_group: ag1, grading_type: "letter_grade",
                                grading_standard: gs, points_possible: 10, due_at: 1.week.from_now.change(usec: 0))
a4 = course.assignments.create!(title: "Manual post", assignment_group: ag2, points_possible: 20)
a4.ensure_post_policy(post_manually: true)
course.assignments.create!(title: "Draft Unpublished", assignment_group: ag1, points_possible: 5, workflow_state: "unpublished")
a6 = course.assignments.create!(title: "No due", assignment_group: ag1, points_possible: 0, submission_types: "online_url")

a1.submit_homework(student, submission_type: "online_text_entry", body: "done")
a1.grade_student(student, grade: "9", grader: teacher)
a1.add_submission_comment(student, author: teacher, comment: "Nice work!", attempt: 1)
a1.add_submission_comment(student, author: student, comment: "Thanks", attempt: 1)
a1.add_submission_comment(student, author: teacher, comment: "draft one", draft_comment: true)
a2.grade_student(student, grade: "77", grader: teacher)
a3.grade_student(student, grade: "Winner", grader: teacher)
a4.grade_student(student, grade: "15", grader: teacher)
a4.add_submission_comment(student, author: teacher, comment: "hidden until posted", hidden: true)
a6.submit_homework(student, submission_type: "online_url", url: "http://example.com")
status = CustomGradeStatus.active.find_by(root_account_id: root.id) || CustomGradeStatus.create!(name: "W12 Status", color: "#000000", root_account_id: root.id, created_by: teacher)
a2.submissions.find_by(user: student).update!(custom_grade_status: status)

m = course.context_modules.create!(name: "Week 1", workflow_state: "active")
m.add_item(type: "assignment", id: a1.id)
m.add_item(type: "context_module_sub_header", title: "Header")
page = course.wiki_pages.create!(title: "W12 page", body: "x")
m.add_item(type: "wiki_page", id: page.id)
m2 = course.context_modules.create!(name: "Week 2", workflow_state: "active")
m2.add_item(type: "assignment", id: a1.id)
m2.add_item(type: "assignment", id: a2.id)

File.write(ARGV[0], JSON.pretty_generate({
  course_id: course.id,
  student_id: student.id,
  past_gp: past.id,
  current_gp: current.id,
  teacher_pid: tp.id,
  student_pid: sp.id,
  observer_pid: obp.id,
  outsider_pid: op.id
}))
