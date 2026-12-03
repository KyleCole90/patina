# files-a: files#index contexts for users with several enrollments.
# s2: a completed enrollment in course2 and a group there (hidden), and a
# group in course (shown). teacher: a second, TA enrollment in course.
e_s2_done = course2.enroll_student(s2, enrollment_state: "active")
e_s2_done.complete
cat2 = course2.group_categories.create!(name: "Two Projects")
g2 = course2.groups.create!(name: "Team Two", group_category: cat2)
g2.add_user(s2, "accepted")
group.add_user(s2, "accepted")
course.enroll_ta(teacher, enrollment_state: "active", allow_multiple_enrollments: true)
