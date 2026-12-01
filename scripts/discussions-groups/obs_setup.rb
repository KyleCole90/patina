# frozen_string_literal: true
# Fixture for the course home's coming-up due dates as an observer (wave 15).
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
def observe(course, obs, stu)
  e = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active")
  e.update_attribute(:associated_user_id, stu.id)
end
def course_with(name)
  c = Course.create!(name:, account: Account.default)
  c.offer!
  c
end
out = { pages: [] }
# one observed student: section overrides, plain dates, no date
c1 = course_with("Obs One")
s1 = c1.course_sections.create!(name: "Section 1")
stu, _ = mk("Obs Student")
c1.enroll_user(stu, "StudentEnrollment", enrollment_state: "active", section: c1.default_section)
obs, obs_p = mk("Obs Observer")
observe(c1, obs, stu)
a1 = c1.assignments.create!(title: "DA mine", points_possible: 10, submission_types: "online_text_entry", only_visible_to_overrides: true)
a1.assignment_overrides.create!(set: c1.default_section, due_at: 2.days.from_now, due_at_overridden: true)
a2 = c1.assignments.create!(title: "DA other", points_possible: 10, submission_types: "online_text_entry", only_visible_to_overrides: true)
a2.assignment_overrides.create!(set: s1, due_at: 3.days.from_now, due_at_overridden: true)
c1.assignments.create!(title: "Plain due", points_possible: 10, submission_types: "online_text_entry", due_at: 4.days.from_now)
a4 = c1.assignments.create!(title: "Both sections", points_possible: 10, submission_types: "online_text_entry", due_at: 5.days.from_now)
a4.assignment_overrides.create!(set: c1.default_section, due_at: 6.days.from_now, due_at_overridden: true)
a4.assignment_overrides.create!(set: s1, due_at: 7.days.from_now, due_at_overridden: true)
out[:obs_p] = obs_p.id
out[:pages] << ["observer one student", "/courses/#{c1.id}", "obs", 200]
# no observed student
c2 = course_with("Obs None")
lone, lone_p = mk("Lone Observer")
c2.enroll_user(lone, "ObserverEnrollment", enrollment_state: "active")
c2.assignments.create!(title: "Plain due 2", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.from_now)
out[:lone_p] = lone_p.id
out[:pages] << ["observer no student", "/courses/#{c2.id}", "lone", 200]
# two observed students
c3 = course_with("Obs Two")
st_a, _ = mk("Two A")
st_b, _ = mk("Two B")
sec = c3.course_sections.create!(name: "B section")
c3.enroll_user(st_a, "StudentEnrollment", enrollment_state: "active")
c3.enroll_user(st_b, "StudentEnrollment", enrollment_state: "active", section: sec)
two, two_p = mk("Two Observer")
observe(c3, two, st_a)
e = c3.enroll_user(two, "ObserverEnrollment", enrollment_state: "active", allow_multiple_enrollments: true)
e.update_attribute(:associated_user_id, st_b.id)
a5 = c3.assignments.create!(title: "Split", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.from_now)
a5.assignment_overrides.create!(set: sec, due_at: 3.days.from_now, due_at_overridden: true)
out[:two_p] = two_p.id
out[:pages] << ["observer two students", "/courses/#{c3.id}", "two", 200]
# as the spec's observer_setup: unpublished course, invited observer
c4 = Course.create!(name: "Obs Invited", account: Account.default)
iobs, iobs_p = mk("Invited Observer")
ie = c4.enroll_user(iobs, "ObserverEnrollment")
istu, _ = mk("Invited Student")
c4.enroll_user(istu, "StudentEnrollment", enrollment_state: "active", section: c4.default_section)
ie.update_attribute(:associated_user_id, istu.id)
a6 = c4.assignments.create!(title: "DA invited", points_possible: 10, submission_types: "online_text_entry", only_visible_to_overrides: true)
a6.assignment_overrides.create!(set: c4.default_section, due_at: 2.days.from_now, due_at_overridden: true)
out[:iobs_p] = iobs_p.id
out[:pages] << ["invited observer, unpublished course", "/courses/#{c4.id}", "iobs", 200]
puts out.to_json
