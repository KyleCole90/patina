# frozen_string_literal: true
# Gate 1 fixtures for GET /api/v1/courses?include[]=needs_grading_count.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("NG Teacher"); ta = mk.("NG TA"); s = mk.("NG Student"); s2 = mk.("NG Student 2"); d = mk.("NG Designer")
c = Course.create!(name: "NG Course", account: root); c.offer!
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_ta(ta, enrollment_state: "active")
c.enroll_designer(d, enrollment_state: "active")
[s, s2].each { |u| c.enroll_student(u, enrollment_state: "active") }
g = c.assignment_groups.create!(name: "group")
a1 = c.assignments.create!(title: "a1", assignment_group: g, points_possible: 10, submission_types: "online_text_entry")
a2 = c.assignments.create!(title: "a2", assignment_group: g, points_possible: 10, submission_types: "online_text_entry")
a1.submit_homework(s, submission_type: "online_text_entry", body: "x")
a1.submit_homework(s2, submission_type: "online_text_entry", body: "y")
a2.submit_homework(s, submission_type: "online_text_entry", body: "z")
a2.grade_student(s, grade: 5, grader: t)
c2 = Course.create!(name: "NG Empty", account: root); c2.offer!
c2.enroll_teacher(t, enrollment_state: "active")
gone = Course.create!(name: "NG Deleted", account: root); gone.offer!
gone.enroll_teacher(t, enrollment_state: "active")
gone.destroy
token = t.access_tokens.create!(purpose: "gate").full_token
puts JSON.generate(root: root.id, gone: gone.id, token:, teacher: t.pseudonyms.first.id, ta: ta.pseudonyms.first.id, student: s.pseudonyms.first.id, designer: d.pseudonyms.first.id)
