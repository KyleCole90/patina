# frozen_string_literal: true

require "json"

ts = Time.now.to_i
root = Account.default
root.name = "Grades Root"
root.save!

term = root.enrollment_terms.create!(name: "W10 GP Term #{ts}")
gpg_all = root.grading_period_groups.create!(title: "Term GP All #{ts}", display_totals_for_all_grading_periods: true)
gp1 = gpg_all.grading_periods.create!(title: "Period 1", start_date: 20.days.ago, end_date: 10.days.ago, close_date: 10.days.ago)
gp2 = gpg_all.grading_periods.create!(title: "Period 2", start_date: 5.days.ago, end_date: 5.days.from_now, close_date: 5.days.from_now)
term.update!(grading_period_group: gpg_all)

c1 = root.courses.create!(name: "Course Term GP #{ts}", enrollment_term: term, workflow_state: "available")
c2 = root.courses.create!(name: "Course No All #{ts}", workflow_state: "available")
gpg_no_all = c2.grading_period_groups.create!(title: "Course GP No All #{ts}", display_totals_for_all_grading_periods: false)
gp3 = gpg_no_all.grading_periods.create!(title: "Past Only", start_date: 30.days.ago, end_date: 15.days.ago, close_date: 15.days.ago)

def mk_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email, password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  [u, p]
end

student, st_p = mk_user(root, "Student GP", "w10_gp_st_#{ts}@example.com")
e1 = c1.enroll_student(student, enrollment_state: "active")
e2 = c2.enroll_student(student, enrollment_state: "active")

Score.create!(enrollment: e1, current_score: 88.5, final_score: 88.5, course_score: true, workflow_state: "active")
Score.create!(enrollment: e1, grading_period: gp1, current_score: 75.0, final_score: 75.0, course_score: false, workflow_state: "active")
Score.create!(enrollment: e1, grading_period: gp2, current_score: 92.25, final_score: 92.25, course_score: false, workflow_state: "active")
Score.create!(enrollment: e2, current_score: 80.0, final_score: 80.0, course_score: true, workflow_state: "active")
Score.create!(enrollment: e2, grading_period: gp3, current_score: 81.0, final_score: 81.0, course_score: false, workflow_state: "active")

other, ot_p = mk_user(root, "Other User", "w10_gp_ot_#{ts}@example.com")

puts JSON.generate(
  courses: { c1: c1.id, c2: c2.id },
  periods: { gp1: gp1.id, gp2: gp2.id, gp3: gp3.id },
  users: {
    student: { id: student.id, pseudonym: st_p.id },
    other: { id: other.id, pseudonym: ot_p.id }
  }
)
