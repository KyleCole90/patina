# frozen_string_literal: true
# Seeds a course with Mastery Paths (conditional_release) enabled to diff
# GET /api/v1/courses/:id/module_item_sequence.
require "json"

Account.ensure_dummy_root_account
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default
root.settings[:enable_as_lms] = true
root.settings[:conditional_release] = true
root.save!

def mk_user(name, email)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: email, account: Account.default, workflow_state: "active")
  [u, p.id]
end

teacher, teacher_pid = mk_user("Teacher", "cyoe_t@example.com")
student, student_pid = mk_user("Student", "cyoe_s@example.com")
outsider, outsider_pid = mk_user("Outsider", "cyoe_o@example.com")

c = root.courses.create!(name: "CYOE Course", workflow_state: "available")
c.conditional_release = true
c.save!
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")

m1 = c.context_modules.create!(name: "Mod 1", workflow_state: "active")
asg1 = c.assignments.create!(title: "Asg No Rule", points_possible: 10, workflow_state: "published")
asg2 = c.assignments.create!(title: "Asg Unlinked", points_possible: 10, workflow_state: "published")
asg_rule = c.assignments.create!(title: "Asg With Rule", points_possible: 10, workflow_state: "published")
asg_target = c.assignments.create!(title: "Asg Target", points_possible: 10, workflow_state: "published")
page1 = c.wiki_pages.create!(title: "Page CYOE", body: "hi", workflow_state: "active")
quiz1 = c.quizzes.create!(title: "Quiz CYOE", workflow_state: "available", points_possible: 5)

t1 = m1.add_item(type: "assignment", id: asg1.id)
t2 = m1.add_item(type: "wiki_page", id: page1.id)
t3 = m1.add_item(type: "quiz", id: quiz1.id)
t4 = m1.add_item(type: "assignment", id: asg_rule.id)

rule = c.conditional_release_rules.create!(trigger_assignment: asg_rule)
sr = rule.scoring_ranges.create!(lower_bound: 0.5, upper_bound: 1.0)
aset = sr.assignment_sets.create!
aset.assignment_set_associations.create!(assignment: asg_target)

puts({
  course: c.id,
  asg1: asg1.id, asg2: asg2.id, asg_rule: asg_rule.id,
  page_url: page1.url, quiz1: quiz1.id,
  t1: t1.id, t2: t2.id, t3: t3.id, t4: t4.id,
  teacher_pid:, student_pid:, outsider_pid:
}.to_json)
