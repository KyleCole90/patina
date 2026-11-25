# frozen_string_literal: true
# Seeds deterministic fixtures in slot DB for graphql-modules HTTP parity tests
# (GetModuleItemsQuery all item types + overrides + blueprint, and
# GetCourseModulesForPeerReviews plain + Apollo + unauthorized).

require "json"
require "stringio"

tag = "gqlmod_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user(root, name, email)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Mod Teacher", "#{tag}_teacher@example.com")
student1, student1_p = make_user(root, "Mod Student One", "#{tag}_s1@example.com")
student2, student2_p = make_user(root, "Mod Student Two", "#{tag}_s2@example.com")
outsider, outsider_p = make_user(root, "Mod Outsider", "#{tag}_out@example.com")

course = root.courses.create!(name: "GQL Modules Parity Course", workflow_state: "available")
sec_a = course.course_sections.create!(name: "Section A")
sec_b = course.course_sections.create!(name: "Section B")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student1, enrollment_state: "active", section: sec_a)
course.enroll_student(student2, enrollment_state: "active", section: sec_b)

course.wiki
root_folder = Folder.root_folders(course).first

# External tool
tool = course.context_external_tools.create!(
  name: "Parity LTI Tool",
  consumer_key: "key",
  shared_secret: "secret",
  url: "https://example.com/lti/launch",
  workflow_state: "public"
)

# Files
f1 = course.attachments.create!(
  display_name: "lecture_notes.pdf",
  filename: "lecture_notes.pdf",
  content_type: "application/pdf",
  size: 2048,
  folder: root_folder,
  uploaded_data: StringIO.new("a" * 2048)
)
f2 = course.attachments.create!(
  display_name: "locked_notes.txt",
  filename: "locked_notes.txt",
  content_type: "text/plain",
  size: 512,
  folder: root_folder,
  locked: true,
  uploaded_data: StringIO.new("b" * 512)
)

# Wiki pages (normal + front page)
p1 = course.wiki_pages.create!(title: "Overview Page", body: "<p>Hi</p>", workflow_state: "active")
p_front = course.wiki_pages.create!(title: "Home Front Page", body: "<p>Front</p>", workflow_state: "active")
p_front.set_as_front_page!

# Assignments:
# a1: plain + overrides (section A + ADHOC student2) + submission from student1
ag = course.assignment_groups.create!(name: "Assignments", position: 1)
a1 = course.assignments.create!(
  title: "Essay With Overrides",
  assignment_group: ag,
  points_possible: 100.0,
  submission_types: "online_text_entry",
  due_at: Time.utc(2026, 12, 10, 23, 59, 0),
  workflow_state: "published"
)
a1.assignment_overrides.create!(
  set_type: "CourseSection",
  set_id: sec_a.id,
  title: sec_a.name,
  due_at: Time.utc(2026, 12, 5, 23, 59, 0),
  due_at_overridden: true
)
adhoc_ov = a1.assignment_overrides.create!(
  set_type: "ADHOC",
  title: "1 student",
  due_at: Time.utc(2026, 12, 15, 23, 59, 0),
  due_at_overridden: true
)
adhoc_ov.assignment_override_students.create!(user: student2, assignment: a1)
a1.submit_homework(student1, submission_type: "online_text_entry", body: "My essay")

# a2: peer review assignment (non-anonymous)
a_pr = course.assignments.create!(
  title: "Peer Review Essay",
  assignment_group: ag,
  points_possible: 50.0,
  submission_types: "online_text_entry",
  due_at: Time.utc(2026, 12, 20, 23, 59, 0),
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: false,
  peer_review_count: 1
)
sub_s2 = a_pr.submit_homework(student2, submission_type: "online_text_entry", body: "S2 work")
a_pr.submit_homework(student1, submission_type: "online_text_entry", body: "S1 work")
a_pr.assign_peer_review(student1, student2)

# a3: anonymous peer review assignment
a_anon_pr = course.assignments.create!(
  title: "Anonymous Peer Review Essay",
  assignment_group: ag,
  points_possible: 25.0,
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: true,
  peer_review_count: 1
)
a_anon_pr.submit_homework(student2, submission_type: "online_text_entry", body: "Anon S2 work")
a_anon_pr.assign_peer_review(student1, student2)

# Quizzes (graded quiz with assignment + practice quiz without assignment + New Quiz LTI)
course.enable_feature! :quizzes_next
nq_tool = course.context_external_tools.create!(
  name: "New Quizzes",
  tool_id: "Quizzes 2",
  consumer_key: "nq_key",
  shared_secret: "nq_secret",
  url: "https://example.com/nq/launch",
  workflow_state: "public"
)
nq_asgn = course.assignments.create!(
  title: "New Quiz LTI One",
  assignment_group: ag,
  points_possible: 30.0,
  submission_types: "external_tool",
  external_tool_tag_attributes: { url: nq_tool.url, content: nq_tool },
  workflow_state: "published"
)
q_graded = course.quizzes.create!(
  title: "Graded Quiz",
  quiz_type: "assignment",
  points_possible: 20.0,
  due_at: Time.utc(2026, 12, 12, 23, 59, 0)
)
q_graded.publish!
q_practice = course.quizzes.create!(
  title: "Practice Quiz",
  quiz_type: "practice_quiz"
)
q_practice.publish!

# Discussions (ungraded with student entry + graded)
d_ungraded = course.discussion_topics.create!(title: "Open Forum", message: "<p>Chat</p>", workflow_state: "active")
d_ungraded.discussion_entries.create!(user: student1, message: "<p>Student post</p>")

d_graded = course.discussion_topics.create!(
  title: "Graded Discussion",
  message: "<p>Debate</p>",
  workflow_state: "active",
  assignment: course.assignments.create!(
    title: "Graded Discussion",
    assignment_group: ag,
    points_possible: 15.0,
    submission_types: "discussion_topic",
    due_at: Time.utc(2026, 12, 8, 23, 59, 0),
    workflow_state: "published"
  )
)

# Module 1: all item types!
m1 = course.context_modules.create!(name: "All Items Module", position: 1, workflow_state: "active")
m1.add_item(type: "context_module_sub_header", title: "Section Header")
m1.add_item(type: "external_url", title: "Reference Link", url: "https://example.com/ref", new_tab: true)
m1.add_item(type: "context_external_tool", id: tool.id, title: "LTI Tool Item")
m1.add_item(type: "context_external_tool", url: "https://example.com/tool-inline", title: "Inline Tool Item")
m1.add_item(type: "attachment", id: f1.id)
m1.add_item(type: "attachment", id: f2.id)
m1.add_item(type: "wiki_page", id: p1.id)
m1.add_item(type: "wiki_page", id: p_front.id)
m1.add_item(type: "assignment", id: a1.id)
m1.add_item(type: "assignment", id: a_pr.id)
m1.add_item(type: "assignment", id: a_anon_pr.id)
m1.add_item(type: "quiz", id: q_graded.id)
m1.add_item(type: "quiz", id: q_practice.id)
m1.add_item(type: "discussion_topic", id: d_ungraded.id)
m1.add_item(type: "discussion_topic", id: d_graded.id)

# Module 2: module with active section override
m2 = course.context_modules.create!(name: "Overridden Module", position: 2, workflow_state: "active")
m2.assignment_overrides.create!(
  set_type: "CourseSection",
  set_id: sec_a.id,
  title: sec_a.name
)
a_mod_ov = course.assignments.create!(
  title: "Module Overridden Assignment",
  assignment_group: ag,
  points_possible: 10.0,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
m2.add_item(type: "assignment", id: a_mod_ov.id)

# Master (Blueprint) course with locked & unlocked items
bp_course = root.courses.create!(name: "Blueprint Course", workflow_state: "available")
bp_course.enroll_teacher(teacher, enrollment_state: "active")
bp_template = MasterCourses::MasterTemplate.set_as_master_course(bp_course)
bp_ag = bp_course.assignment_groups.create!(name: "BP Group")
bp_a_locked = bp_course.assignments.create!(
  title: "BP Locked Assignment",
  assignment_group: bp_ag,
  points_possible: 30.0,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
bp_a_unlocked = bp_course.assignments.create!(
  title: "BP Unlocked Assignment",
  assignment_group: bp_ag,
  points_possible: 20.0,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
bp_locked_mct = bp_template.create_content_tag_for!(bp_a_locked, restrictions: { content: true, points: true })
bp_unlocked_mct = bp_template.create_content_tag_for!(bp_a_unlocked)
bp_mod = bp_course.context_modules.create!(name: "Blueprint Module", position: 1, workflow_state: "active")
bp_mod.add_item(type: "assignment", id: bp_a_locked.id)
bp_mod.add_item(type: "assignment", id: bp_a_unlocked.id)

# Child blueprint course with locked, unlocked, and local items
bp_child = root.courses.create!(name: "Blueprint Child Course", workflow_state: "available")
bp_child.enroll_teacher(teacher, enrollment_state: "active")
bp_sub = bp_template.add_child_course!(bp_child)
bp_child_ag = bp_child.assignment_groups.create!(name: "BP Child Group")
bp_c_locked = bp_child.assignments.create!(
  title: "Child Locked Assignment",
  assignment_group: bp_child_ag,
  migration_id: bp_locked_mct.migration_id,
  workflow_state: "published"
)
bp_c_unlocked = bp_child.assignments.create!(
  title: "Child Unlocked Assignment",
  assignment_group: bp_child_ag,
  migration_id: bp_unlocked_mct.migration_id,
  workflow_state: "published"
)
bp_sub.create_content_tag_for!(bp_c_locked)
bp_sub.create_content_tag_for!(bp_c_unlocked)
bp_c_local = bp_child.assignments.create!(
  title: "Child Local Assignment",
  assignment_group: bp_child_ag,
  workflow_state: "published"
)
bp_child_mod = bp_child.context_modules.create!(name: "Child BP Module", position: 1, workflow_state: "active")
bp_child_mod.add_item(type: "assignment", id: bp_c_locked.id)
bp_child_mod.add_item(type: "assignment", id: bp_c_unlocked.id)
bp_child_mod.add_item(type: "assignment", id: bp_c_local.id)

# Clean course without module overrides for student GetCourseModulesForPeerReviews parity
pr_course = root.courses.create!(name: "Peer Reviews Parity Course", workflow_state: "available")
pr_course.enroll_teacher(teacher, enrollment_state: "active")
pr_course.enroll_student(student1, enrollment_state: "active")
pr_course.enroll_student(student2, enrollment_state: "active")
pr_ag = pr_course.assignment_groups.create!(name: "PR Group", position: 1)
pr_a1 = pr_course.assignments.create!(
  title: "PR Essay",
  assignment_group: pr_ag,
  points_possible: 50.0,
  submission_types: "online_text_entry",
  due_at: Time.utc(2026, 12, 20, 23, 59, 0),
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: false,
  peer_review_count: 1
)
pr_a1.submit_homework(student2, submission_type: "online_text_entry", body: "S2 work")
pr_a1.submit_homework(student1, submission_type: "online_text_entry", body: "S1 work")
pr_a1.assign_peer_review(student1, student2)

pr_a2 = pr_course.assignments.create!(
  title: "Anon PR Essay",
  assignment_group: pr_ag,
  points_possible: 25.0,
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: true,
  peer_review_count: 1
)
pr_a2.submit_homework(student2, submission_type: "online_text_entry", body: "Anon S2 work")
pr_a2.assign_peer_review(student1, student2)

pr_m = pr_course.context_modules.create!(name: "PR Module", position: 1, workflow_state: "active")
pr_m.add_item(type: "assignment", id: pr_a1.id)
pr_m.add_item(type: "assignment", id: pr_a2.id)
pr_m.add_item(type: "context_module_sub_header", title: "PR Header")

puts JSON.generate(
  course_id: course.id,
  pr_course_id: pr_course.id,
  module_all_id: m1.id,
  module_ov_id: m2.id,
  bp_course_id: bp_course.id,
  bp_module_id: bp_mod.id,
  bp_child_module_id: bp_child_mod.id,
  teacher: { user_id: teacher.id, pseudonym_id: teacher_p.id },
  student1: { user_id: student1.id, pseudonym_id: student1_p.id },
  outsider: { user_id: outsider.id, pseudonym_id: outsider_p.id }
)
