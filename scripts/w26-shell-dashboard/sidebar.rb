# Run after w25-shell-dashboard/seed.rb (noshard).
teacher = User.find_by!(name: "Teacher One")
student = User.find_by!(name: "Student One")
other = User.find_by!(name: "Student Two")
grader = User.find_by!(name: "Sub Admin")
course = Course.find_by!(name: "Biology")
root = course.account
due = Time.utc(2026, 12, 11, 14)
Course.transaction do
  mixed = root.courses.create!(name: "Chemistry", course_code: "CHEM", workflow_state: "available")
  [teacher, student, other].each { |u| mixed.enroll_student(u, enrollment_state: "active") }
  quiz = mixed.quizzes.create!(title: "Practice <quiz>", quiz_type: "practice_quiz", due_at: due)
  quiz.update_columns(workflow_state: "available", points_possible: 2)
  peer = mixed.assignments.create!(title: "Review me", workflow_state: "published", peer_reviews: true,
                                  submission_types: "online_text_entry", due_at: due + 1.day, peer_reviews_due_at: due + 2.days)
  [student, other].each do |u|
    peer.submit_homework(u, body: "report")
    peer.assign_peer_review(teacher, u)
  end
  course.enroll_teacher(grader, enrollment_state: "active")
  2.times do |i|
    a = course.assignments.create!(title: "Moderate #{i}", submission_types: "online_text_entry",
                                   moderated_grading: true, grader_count: 2, final_grader: teacher)
    a.submit_homework(student, body: "report")
    a.grade_student(student, grade: "1", grader:, provisional: true)
  end
  course.enable_feature!(:peer_review_allocation_and_grading)
  a = course.assignments.create!(title: "Review grades", submission_types: "online_text_entry", peer_reviews: true,
                                 peer_review_count: 2, points_possible: 10)
  child = a.create_peer_review_sub_assignment!(points_possible: 5, due_at: due)
  child.submit_homework(student, body: "review")
end
