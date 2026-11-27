# frozen_string_literal: true
require "json"

account = Account.default
course = Course.create!(name: "Show Rubric Parity", account: account)
course.offer!
ag = course.assignment_groups.create!(name: "Assignments")

teacher = User.create!(name: "SR Teacher", short_name: "SR Teacher")
teacher.pseudonyms.create!(unique_id: "sr_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "SR Student", short_name: "SR Student")
student.pseudonyms.create!(unique_id: "sr_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

outsider = User.create!(name: "SR Outsider", short_name: "SR Outsider")
outsider.pseudonyms.create!(unique_id: "sr_outsider_#{Process.pid}@example.com", account: account)

asg_with_rubric = course.assignments.create!(
  title: "Essay With Rubric",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published",
)
rubric = Rubric.create!(
  context: course,
  title: "Essay Rubric",
  points_possible: 10,
  data: [
    {
      id: "crit1",
      description: "Clarity",
      long_description: "Clear writing",
      points: 10,
      ratings: [
        { id: "rat1", description: "Full Marks", long_description: "Great", points: 10 },
        { id: "rat2", description: "No Marks", long_description: "", points: 0 },
      ],
    },
  ],
)
RubricAssociation.create!(
  rubric: rubric,
  association_object: asg_with_rubric,
  context: course,
  use_for_grading: true,
  purpose: "grading",
)

# Course with enhanced_rubrics enabled
course_enh = Course.create!(name: "Show Rubric Enhanced", account: account)
course_enh.offer!
course_enh.enable_feature!(:enhanced_rubrics)
course_enh.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
ag_enh = course_enh.assignment_groups.create!(name: "Assignments")
asg_enh = course_enh.assignments.create!(
  title: "Enhanced Rubric Essay",
  assignment_group: ag_enh,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published",
)
rubric_enh = Rubric.create!(
  context: course_enh,
  title: "Enhanced Rubric",
  points_possible: 10,
  data: rubric.data,
)
RubricAssociation.create!(
  rubric: rubric_enh,
  association_object: asg_enh,
  context: course_enh,
  use_for_grading: true,
  purpose: "grading",
)

fixtures = {
  course_id: course.id,
  asg_id: asg_with_rubric.id,
  course_enh_id: course_enh.id,
  asg_enh_id: asg_enh.id,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
  outsider: outsider.pseudonym.id,
}
puts "SR_FIXTURES=#{fixtures.to_json}"
