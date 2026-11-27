# frozen_string_literal: true
# Fixtures for assignments#peer_reviews classic HTML parity.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, tag, key, **attrs)
  u = User.create!(name:, **attrs)
  u.pseudonyms.create!(unique_id: "prp_#{key}_#{tag}@example.com", account:)
  u
end
course = Course.create!(name: "Peer Reviews Page Parity", account:)
course.offer!
teacher = mk(account, "PRP Teacher", tag, "t")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
sec2 = course.course_sections.create!(name: "Section Two")
ta = mk(account, "PRP TA", tag, "ta")
course.enroll_user(ta, "TaEnrollment", enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)
names = ["Émile Zola", "alice Alpha", "Bob Beta", "Carol Gamma", "Dan Delta", "Eve Epsilon", "Frank Zeta",
         "Grace Eta", "Heidi Theta", "Ivan Iota", "Judy Kappa", "Mallory Lambda"]
students = names.each_with_index.map do |n, i|
  s = mk(account, n, tag, "s#{i}")
  course.enroll_user(s, "StudentEnrollment", enrollment_state: "active", section: (i.even? ? sec2 : course.default_section))
  s
end
inactive = mk(account, "Ina Inactive", tag, "inact")
course.enroll_user(inactive, "StudentEnrollment", enrollment_state: "inactive")
course.student_view_student
outsider = mk(account, "PRP Outsider", tag, "out")

asg = course.assignments.create!(title: "Peer Review <Classic>", points_possible: 10, submission_types: "online_text_entry",
                                 peer_reviews: true, peer_review_count: 2, workflow_state: "published")
students.first(6).each { |s| asg.submit_homework(s, submission_type: "online_text_entry", body: "essay") }
asg.assign_peer_review(students[0], students[1])
asg.assign_peer_review(students[0], students[2])
r = asg.assign_peer_review(students[1], students[0])
r.complete!
asg.assign_peer_review(students[3], inactive) rescue nil

gc = course.group_categories.create!(name: "PR Groups")
asg_group = course.assignments.create!(title: "Group PR", points_possible: 5, submission_types: "online_text_entry",
                                       peer_reviews: true, group_category: gc, intra_group_peer_reviews: true,
                                       workflow_state: "published")
asg_empty = course.assignments.create!(title: "No subs", submission_types: "online_text_entry", peer_reviews: true,
                                       workflow_state: "published")
asg_nopr = course.assignments.create!(title: "No PR", submission_types: "online_text_entry", workflow_state: "published")
asg_unsub = course.assignments.create!(title: "Unsubmitted", submission_types: "online_text_entry", peer_reviews: true,
                                       automatic_peer_reviews: true, due_at: 2.days.from_now, workflow_state: "published")
asg_unsub.submit_homework(students[4], submission_type: "online_text_entry", body: "x")
rubric = course.rubrics.create!(title: "PR Rubric", data: [{ description: "c", points: 5, id: "c1", ratings: [{ description: "ok", points: 5, id: "r1" }] }])
asg_rub = course.assignments.create!(title: "Rubric PR", points_possible: 5, submission_types: "online_text_entry",
                                     peer_reviews: true, workflow_state: "published")
rubric.associate_with(asg_rub, course, purpose: "grading")

puts "PRP_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, asg_group: asg_group.id, asg_empty: asg_empty.id,
                                     asg_nopr: asg_nopr.id, asg_unsub: asg_unsub.id, asg_rub: asg_rub.id,
                                     teacher: teacher.pseudonym.id, ta: ta.pseudonym.id,
                                     student: students[0].pseudonym.id, outsider: outsider.pseudonym.id)
