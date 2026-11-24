# frozen_string_literal: true
# Seeds deterministic fixtures in the slot DB for GraphQL HTTP parity tests
# (reads + unauthorized checks + write parity). Prints setup JSON to stdout.

require "json"

tag = "gql_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user_and_pseudonym(root, name, email)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user_and_pseudonym(root, "Gql Teacher", "#{tag}_teacher@example.com")
student, student_p = make_user_and_pseudonym(root, "Gql Student", "#{tag}_student@example.com")
outsider, outsider_p = make_user_and_pseudonym(root, "Gql Outsider", "#{tag}_outsider@example.com")

course = root.courses.create!(name: "GraphQL Parity Course", workflow_state: "available")
course.settings = course.settings.merge(show_student_only_module_id: "0", show_teacher_only_module_id: nil)
course.save!

section_a = course.course_sections.create!(name: "Section Alpha")
section_b = course.course_sections.create!(name: "Section Beta")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active", section: section_a)

# Ensure wiki + folders exist
course.wiki
root_folder = Folder.root_folders(course).first
sub_folder = root_folder.sub_folders.create!(name: "Lectures", context: course)

# Assignment groups
ag1 = course.assignment_groups.create!(name: "Homework", position: 1, group_weight: 40.0, rules_hash: { "drop_lowest" => 1 })
ag2 = course.assignment_groups.create!(name: "Exams", position: 2, group_weight: 60.0)

# Assignments (published + unpublished)
a1 = course.assignments.create!(
  title: "Essay 1",
  assignment_group: ag1,
  points_possible: 100.0,
  submission_types: "online_text_entry,online_upload",
  due_at: Time.utc(2026, 12, 1, 23, 59, 0),
  workflow_state: "published",
  position: 1
)
a2 = course.assignments.create!(
  title: "Draft Essay",
  assignment_group: ag1,
  points_possible: 50.0,
  submission_types: "online_text_entry",
  workflow_state: "unpublished",
  position: 2
)

# Wiki pages
p1 = course.wiki_pages.create!(title: "Welcome Page", body: "<p>Hi</p>", workflow_state: "active")
p2 = course.wiki_pages.create!(title: "Draft Page", body: "<p>WIP</p>", workflow_state: "unpublished")

# Discussions
d1 = course.discussion_topics.create!(title: "General Discussion", message: "<p>Hello</p>", workflow_state: "active")
d2 = course.discussion_topics.create!(title: "Draft Discussion", message: "<p>Draft</p>", workflow_state: "unpublished")
d1_participant = d1.update_or_create_participant(current_user: teacher)
d1_participant.update!(preferred_language: "es")
de1 = d1.discussion_entries.create!(user: teacher, message: "<p>First root post</p>")
de2 = d1.discussion_entries.create!(user: student, message: "<p>Student root post</p>")
de3 = d1.discussion_entries.create!(user: student, message: "<p>Student reply</p>", parent_id: de1.id, root_entry_id: de1.id)

# Files
f1 = course.attachments.create!(
  display_name: "syllabus.pdf",
  filename: "syllabus.pdf",
  content_type: "application/pdf",
  size: 1536,
  folder: root_folder,
  uploaded_data: StringIO.new("x" * 1536)
)
f2 = course.attachments.create!(
  display_name: "hidden_notes.txt",
  filename: "hidden_notes.txt",
  content_type: "text/plain",
  size: 512,
  folder: sub_folder,
  locked: true,
  uploaded_data: StringIO.new("y" * 512)
)

# Quizzes
q1 = course.quizzes.create!(title: "Quiz One", points_possible: 20.0)
q1.publish!
q2 = course.quizzes.create!(title: "Draft Quiz", points_possible: 10.0, workflow_state: "unpublished")

# Group
gc = course.group_categories.create!(name: "Project Groups")
grp = gc.groups.create!(name: "Team Alpha", context: course)
grp.add_user(student)

# Modules + Module items
m1 = course.context_modules.create!(
  name: "Week 1",
  position: 1,
  workflow_state: "active",
  require_sequential_progress: true
)
m2 = course.context_modules.create!(
  name: "Week 2",
  position: 2,
  workflow_state: "unpublished",
  prerequisites: [{ id: m1.id, type: "context_module", name: m1.name }]
)
t1 = m1.add_item(type: "context_module_sub_header", title: "Readings")
t2 = m1.add_item(type: "assignment", id: a1.id)
t3 = m1.add_item(type: "wiki_page", id: p1.id)
t4 = m1.add_item(type: "external_url", title: "Docs", url: "https://example.com/docs", new_tab: true)
m2.add_item(type: "context_module_sub_header", title: "Week 2 Header")
m2.add_item(type: "wiki_page", id: p2.id)
m2.add_item(type: "external_url", title: "Ref", url: "https://example.com/ref", new_tab: false)
m1.update!(completion_requirements: [{ id: t2.id, type: "min_score", min_score: 70.0 }])
ContextModuleProgression.create!(context_module: m1, user: teacher, workflow_state: "unlocked", collapsed: false)
m1.evaluate_for(student)
teacher.comment_bank_items.create!(comment: "Great thesis!", course:, assignment: a1)
a1.submit_homework(student, body: "<p>My essay</p>")

# Twin courses for write parity (ReorderModuleItems) on Rails vs Rust
def make_write_course(root, teacher, label)
  c = root.courses.create!(name: "GraphQL Write #{label}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  m_a = c.context_modules.create!(name: "Mod A", position: 1, workflow_state: "active")
  m_b = c.context_modules.create!(name: "Mod B", position: 2, workflow_state: "active")
  i1 = m_a.add_item(type: "context_module_sub_header", title: "Item 1")
  i2 = m_a.add_item(type: "context_module_sub_header", title: "Item 2")
  i3 = m_a.add_item(type: "context_module_sub_header", title: "Item 3")
  { course_id: c.id, mod_a: m_a.id, mod_b: m_b.id, items: [i1.id, i2.id, i3.id] }
end

w_rails = make_write_course(root, teacher, "Rails")
w_rust = make_write_course(root, teacher, "Rust")

# Unpublished course for auth refusal checks
unpub_course = root.courses.create!(name: "Secret Unpublished Course", workflow_state: "created")
unpub_course.enroll_teacher(teacher, enrollment_state: "active")
unpub_course.enroll_student(student, enrollment_state: "active")

# Course with a New Quiz (Quizzes 2 LTI assignment) for quiz_lti parity
nq_course = root.courses.create!(name: "GraphQL New Quizzes Course", workflow_state: "available")
nq_course.enroll_teacher(teacher, enrollment_state: "active")
nq_course.enroll_student(student, enrollment_state: "active")
nq_course.enable_feature!(:quizzes_next)
nq_course.context_external_tools.create!(
  name: "Quizzes.Next",
  consumer_key: "test_key",
  shared_secret: "test_secret",
  tool_id: "Quizzes 2",
  url: "http://example.com/launch"
)
nq_asgn = nq_course.assignments.create!(title: "New Quiz 1", points_possible: 15.0)
nq_asgn.quiz_lti!
nq_asgn.save!
nq_mod = nq_course.context_modules.create!(name: "NQ Module", position: 1, workflow_state: "active")
nq_mod.add_item(type: "assignment", id: nq_asgn.id)

puts JSON.pretty_generate(
  root_account_id: root.id,
  teacher_id: teacher.id,
  teacher_pseudonym_id: teacher_p.id,
  student_id: student.id,
  student_pseudonym_id: student_p.id,
  outsider_id: outsider.id,
  outsider_pseudonym_id: outsider_p.id,
  course_id: course.id,
  unpub_course_id: unpub_course.id,
  nq_course_id: nq_course.id,
  nq_module_id: nq_mod.id,
  module1_id: m1.id,
  module2_id: m2.id,
  discussion1_id: d1.id,
  assignment1_id: a1.id,
  group_id: grp.id,
  write_rails: w_rails,
  write_rust: w_rust
)
