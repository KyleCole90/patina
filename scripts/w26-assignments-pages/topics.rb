course = root.courses.create!(name: "Discussion overrides", workflow_state: "available")
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
out[:course] = course.id
group = course.assignment_groups.create!(name: "Seminars")
out[:group] = group.id
assignment = course.assignments.create!(title: "Topic", assignment_group: group, submission_types: "discussion_topic", points_possible: 10)
assignment.discussion_topic.update!(message: "Discuss", user: users["teach"], discussion_type: "threaded")
out[:topic] = assignment.discussion_topic.id
puts out.to_json
