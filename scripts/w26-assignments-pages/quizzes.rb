quiet = root.courses.create!(name: "Quiz changes", workflow_state: "available", time_zone: "America/New_York")
quiet.enroll_teacher(users["teach"], enrollment_state: "active")
quiet.enroll_student(users["stu"], enrollment_state: "active")
out[:quiet] = quiet.id
group = quiet.assignment_groups.create!(name: "Quizzes")
out[:classic] = quiet.quizzes.create!(title: "Practice", quiz_type: "practice_quiz", workflow_state: "created").id
graded = quiet.quizzes.create!(title: "Graded", quiz_type: "assignment", assignment_group: group, workflow_state: "created")
out[:linked] = graded.assignment_id
%w[published unpublished].each do |state|
  out[state] = quiet.assignments.create!(title: state, points_possible: 5, submission_types: "online_text_entry", workflow_state: state).id
end
sent = quiet.assignments.create!(title: "Submitted", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
sent.submit_homework(users["stu"], submission_type: "online_text_entry", body: "answer")
out[:sent] = sent.id
puts out.to_json
