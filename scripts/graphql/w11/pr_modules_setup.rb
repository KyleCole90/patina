# frozen_string_literal: true
# Fixtures for Wave 11 GetCourseModulesForPeerReviews (module & DA item overrides).
require "json"

tag = "w11prm_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
teacher, tp = mk.call("teacher")
s1, s1p = mk.call("student1")
s2, s2p = mk.call("student2")
obs, obsp = mk.call("observer")
outsider, op = mk.call("outsider")

course = root.courses.create!(name: "PRM #{tag}", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Section 1")
sec2 = course.course_sections.create!(name: "Section 2")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active", section: sec2)
obs_enr = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", section: sec1)
obs_enr.update!(associated_user_id: s1.id)

# Module 1: visible to everyone, contains DA-overridden assignment (only sec1) + shared assignment
m1 = course.context_modules.create!(name: "Mod Shared", workflow_state: "active")
a_shared = course.assignments.create!(name: "Shared Asgn", workflow_state: "published", peer_reviews: true, peer_review_count: 1)
a_sec1 = course.assignments.create!(name: "Sec1 Only Asgn", workflow_state: "published", only_visible_to_overrides: true, peer_reviews: true)
a_sec1.assignment_overrides.create!(set_type: "CourseSection", set_id: sec1.id, title: "Sec1")
m1.add_item(type: "assignment", id: a_shared.id)
m1.add_item(type: "assignment", id: a_sec1.id)

# Module 2: overridden to Section 2 only
m2 = course.context_modules.create!(name: "Mod Sec2 Only", workflow_state: "active")
m2.assignment_overrides.create!(set_type: "CourseSection", set_id: sec2.id, title: "Sec2 Mod")
a_m2 = course.assignments.create!(name: "M2 Asgn", workflow_state: "published")
m2.add_item(type: "assignment", id: a_m2.id)

# Module 3: overridden to s1 adhoc
m3 = course.context_modules.create!(name: "Mod S1 Adhoc", workflow_state: "active")
ov3 = m3.assignment_overrides.create!(set_type: "ADHOC", title: "S1 Only")
ov3.assignment_override_students.create!(user: s1)
a_m3 = course.assignments.create!(name: "M3 Asgn", workflow_state: "published")
m3.add_item(type: "assignment", id: a_m3.id)

puts JSON.generate(
  "course_id" => course.id,
  "teacher_pid" => tp.id,
  "s1_pid" => s1p.id,
  "s2_pid" => s2p.id,
  "obs_pid" => obsp.id,
  "outsider_pid" => op.id
)
