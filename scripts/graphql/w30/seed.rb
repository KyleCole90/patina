# frozen_string_literal: true

# w30 graphql-coverage gate fixtures: populated rows for the UI documents
# the Rust registry did not answer at cp29. Writes the ids as JSON to ARGV[0].
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W30 #{name}", sortable_name: "#{name}, W30")
  p = u.pseudonyms.create!(unique_id: "w30_#{name.downcase}_#{tag}", account: root)
  u.communication_channels.create!(path: "w30_#{name.downcase}_#{tag}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  [u, p]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
student2, sp2 = mk.call("Student2")
outsider, op = mk.call("Outsider")
admin, ap = mk.call("Admin")
root.account_users.create!(user: admin)
course = Course.create!(name: "W30 #{tag}", course_code: "W30", account: root, workflow_state: "available")
section = course.default_section
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
group = course.assignment_groups.create!(name: "w30 group", group_weight: 50)
group2 = course.assignment_groups.create!(name: "w30 other group")

# rubric with an outcome
outcome = course.created_learning_outcomes.create!(title: "w30 outcome", short_description: "w30 outcome",
                                                    description: "<p>desc</p>", calculation_method: "highest")
course.root_outcome_group.add_outcome(outcome)
rubric = course.rubrics.create!(title: "w30 rubric", user: teacher, context: course, points_possible: 10,
                                data: [{ id: "c1", description: "Crit", long_description: "", points: 10,
                                         ratings: [{ id: "r1", description: "Full", points: 10 }, { id: "r2", description: "None", points: 0 }] },
                                       { id: "c2", description: "Outcome crit", long_description: "", points: 3, learning_outcome_id: outcome.id,
                                         ratings: [{ id: "r3", description: "Exceeds", points: 3 }, { id: "r4", description: "No", points: 0 }] }])

a = course.assignments.create!(title: "w30 a", assignment_group: group, points_possible: 10, submission_types: "online_text_entry",
                               workflow_state: "published", due_at: Time.zone.parse("2026-12-20T12:00:00Z"))
assoc = rubric.associate_with(a, course, purpose: "grading", use_for_grading: true)
a2 = course.assignments.create!(title: "w30 b", assignment_group: group2, points_possible: 5, submission_types: "online_upload",
                                workflow_state: "published")
a3 = course.assignments.create!(title: "w30 unpublished", assignment_group: group, points_possible: 1, workflow_state: "unpublished")
sub = a.submit_homework(student, body: "hi")
a.grade_student(student, grade: "8", grader: teacher)
sub.reload
sub.add_comment(author: teacher, comment: "nice")
a.grade_student(student2, grade: "3", grader: teacher)
assoc.assess(user: student, assessor: teacher, artifact: sub,
             assessment: { assessment_type: "grading", criterion_c1: { points: 8, comments: "ok" } })

# discussions: an ungraded topic with entries from both students, a graded one
topic = course.discussion_topics.create!(title: "w30 topic", message: "<p>m</p>", user: teacher, workflow_state: "active")
e1 = topic.discussion_entries.create!(message: "<p>student root</p>", user: student)
e2 = topic.discussion_entries.create!(message: "<p>student2 root</p>", user: student2)
e3 = topic.discussion_entries.create!(message: "<p>student reply</p>", user: student, parent_entry: e2)
topic.discussion_entries.create!(message: "<p>teacher root</p>", user: teacher)
ga = course.assignments.create!(title: "w30 graded topic", assignment_group: group, points_possible: 4,
                                submission_types: "discussion_topic", workflow_state: "published")
gtopic = course.discussion_topics.create!(title: "w30 graded topic", message: "<p>g</p>", user: teacher, assignment: ga)
gtopic.discussion_entries.create!(message: "<p>graded post</p>", user: student)
ga.grade_student(student, grade: "3", grader: teacher)
announcement = course.announcements.create!(title: "w30 ann", message: "<p>a</p>", user: teacher)

# modules
mod = course.context_modules.create!(name: "w30 module")
mi1 = mod.add_item(type: "assignment", id: a.id)
mi2 = mod.add_item(type: "discussion_topic", id: topic.id)
mi3 = mod.add_item(type: "assignment", id: a2.id)

# notification policy override for the student in this course
cc = student.communication_channels.first
[["Assignment Due Date Changed", "Due Date"], ["Assignment Due Date Override Changed", "Due Date"],
 ["Submission Graded", "Grading"], ["New Discussion Topic", "Discussion"], ["New Announcement", "Announcement"],
 ["Confirm Registration", "Registration"], ["Conversation Message", "Conversation Message"]].each do |name, category|
  Notification.create!(name:, category:, subject: "w30")
end
notif = Notification.where(category: "Due Date").first
NotificationPolicyOverride.create!(context: course, communication_channel: cc, notification: notif, frequency: "daily") if notif

# outcome mastery settings
OutcomeCalculationMethod.create!(context: root, calculation_method: "decaying_average", calculation_int: 65) unless root.outcome_calculation_method
OutcomeCalculationMethod.create!(context: course, calculation_method: "n_mastery", calculation_int: 3)
OutcomeProficiency.find_or_create_default!(course) rescue nil
root.outcome_proficiency || OutcomeProficiency.find_or_create_default!(root)

# an account rubric
arubric = root.rubrics.create!(title: "w30 account rubric", user: admin, context: root, points_possible: 2,
                               data: [{ id: "ac1", description: "A", long_description: "", points: 2,
                                        ratings: [{ id: "ar1", description: "ok", points: 2 }, { id: "ar2", description: "no", points: 0 }] }])
RubricAssociation.create!(rubric: arubric, association_object: root, context: root, purpose: "bookmark")

# favorites and groups
student.favorites.create!(context: course)
cat = course.group_categories.create!(name: "w30 set")
g = course.groups.create!(name: "w30 g", group_category: cat)
g.add_user(student)

File.write(ARGV[0], JSON.generate({
  teacher_pid: tp.id, student_pid: sp.id, student2_pid: sp2.id, outsider_pid: op.id, admin_pid: ap.id,
  root: root.id, teacher_id: teacher.id, student_id: student.id, student2_id: student2.id, admin_id: admin.id,
  course: course.id, section: section.id, assignment: a.id, assignment2: a2.id, assignment3: a3.id,
  submission: sub.id, rubric: rubric.id, rubric_association: assoc.id, account_rubric: arubric.id, outcome: outcome.id,
  topic: topic.id, entry1: e1.id, entry2: e2.id, entry3: e3.id, graded_topic: gtopic.id, graded_assignment: ga.id,
  announcement: announcement.id, module: mod.id, module_items: [mi1.id, mi2.id, mi3.id], channel: cc.id,
  group_category: cat.id, group: g.id, assignment_group: group.id, assignment_group2: group2.id, tag: tag
}))
