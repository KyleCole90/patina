# frozen_string_literal: true
# Gate 1 fixtures for course_json nicknames and term date overrides.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("Json Teacher"); s = mk.("Json Student")
term = root.enrollment_terms.create!(name: "Overridden Term", start_at: 10.days.ago, end_at: 20.days.from_now)
term.enrollment_dates_overrides.create!(enrollment_type: "StudentEnrollment", start_at: 5.days.ago, end_at: 40.days.from_now, context: root)
term.enrollment_dates_overrides.create!(enrollment_type: "TeacherEnrollment", end_at: 60.days.from_now, context: root)
c1 = Course.create!(name: "Json One", account: root, enrollment_term: term); c1.offer!
c2 = Course.create!(name: "Json Two", account: root); c2.offer!
[c1, c2].each { |c| c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active") }
c1.enroll_student(t, enrollment_state: "active", allow_multiple_enrollments: true) if ARGV[0] == "mixed"
s.set_preference(:course_nicknames, c1.id, "My nickname")
t.set_preference(:course_nicknames, c2.id, "Teacher nick")
puts JSON.generate(c1: c1.id, c2: c2.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id)
