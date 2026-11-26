# frozen_string_literal: true
require "json"

account = Account.default
account.enable_feature!(:peer_review_allocation_and_grading)
course = Course.create!(name: "SubAsg Parity", account: account)
course.offer!
course.enable_feature!(:peer_review_allocation_and_grading)

ag = course.assignment_groups.create!(name: "Assignments")

teacher = User.create!(name: "SA Teacher", short_name: "SA Teacher")
teacher.pseudonyms.create!(unique_id: "sa_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "SA Student", short_name: "SA Student")
student.pseudonyms.create!(unique_id: "sa_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

outsider = User.create!(name: "SA Outsider", short_name: "SA Outsider")
outsider.pseudonyms.create!(unique_id: "sa_outsider_#{Process.pid}@example.com", account: account)

asg = course.assignments.create!(
  title: "Peer Review Parent",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  peer_reviews: true,
  due_at: 2.days.from_now,
  workflow_state: "published",
)
pr_sub = asg.reload.peer_review_sub_assignment
if pr_sub
  pr_sub.update!(points_possible: 5, due_at: 3.days.from_now, workflow_state: "published")
else
  pr_sub = PeerReviewSubAssignment.create!(
    context: course,
    parent_assignment: asg,
    assignment_group: ag,
    title: "Peer Review Parent",
    points_possible: 5,
    grading_type: "points",
    submission_types: "none",
    due_at: 3.days.from_now,
    workflow_state: "published",
  )
end

fixtures = {
  course_id: course.id,
  assignment_id: asg.id,
  pr_sub_id: pr_sub.id,
  student_id: student.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
  outsider: outsider.pseudonym.id,
}
puts "SA_FIXTURES=#{fixtures.to_json}"
