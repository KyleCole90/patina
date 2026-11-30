# frozen_string_literal: true
# Gate 1 fixtures for /courses with enrollment-state buckets: future terms,
# restricted future view and listing, an invitation, concluded courses.
require "json"
root = Account.default
root.settings[:allow_invitation_previews] = ARGV[0] == "preview"
root.save!
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
term = root.enrollment_terms.create!(name: "Future Term #{rand(10**6)}", start_at: 1.week.from_now, end_at: 1.month.from_now)
sub = Account.create!(name: "Listing Sub", parent_account: root)
sub.settings[:restrict_student_future_listing] = { value: true }
sub.save!
s = mk.("Index Student"); t = mk.("Index Teacher"); inv = mk.("Index Invitee")
c1 = Course.create!(name: "a future course", account: root, enrollment_term: term); c1.offer!
c1.enroll_student(s, enrollment_state: "active")
c2 = Course.create!(name: "a restricted future course", account: root, enrollment_term: term, restrict_student_future_view: true); c2.offer!
c2.enroll_student(s)
c3 = Course.create!(name: "unlisted future course", account: sub, enrollment_term: term, restrict_student_future_view: true); c3.offer!
c3.enroll_student(s)
c4 = Course.create!(name: "current course", account: root); c4.offer!
c4.enroll_student(s, enrollment_state: "active")
c4.enroll_teacher(t, enrollment_state: "active")
c5 = Course.create!(name: "old course", account: root, conclude_at: 1.day.ago, restrict_enrollments_to_course_dates: true); c5.offer!
c5.enroll_student(s, enrollment_state: "active")
c6 = Course.create!(name: "teacher future", account: root, start_at: 1.week.from_now, restrict_enrollments_to_course_dates: true)
c6.enroll_teacher(t, enrollment_state: "active")
c4.enroll_student(inv)
inv.communication_channels.create!(path: "invitee#{rand(10**6)}@example.com", path_type: "email").confirm!
EnrollmentState.where(enrollment_id: Enrollment.where(user_id: [s.id, t.id, inv.id]).select(:id)).find_each(&:ensure_current_state)
puts JSON.generate(student: s.pseudonyms.first.id, teacher: t.pseudonyms.first.id, invitee: inv.pseudonyms.first.id)
