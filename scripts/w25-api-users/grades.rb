root.enable_feature!(:restrict_quantitative_data)
gs = GradingStandard.create!(context: root, title: "Grades", data: [["Pass", 0.6], ["Fail", 0.0]])
course.update_columns(grading_standard_id: gs.id)
course.restrict_quantitative_data = true
course.save!
se = course.enrollments.find_by!(user:)
score = se.find_score || se.scores.create!(course_score: true)
score.update_columns(current_score: 81.0, final_score: 81.0)
ids.merge!(gs: gs.id)
second = Course.create!(name: "Second", account: root, workflow_state: "available")
second.enroll_student(user, enrollment_state: "active")
second.enroll_teacher(other, enrollment_state: "active")
