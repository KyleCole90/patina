# frozen_string_literal: true
# Seeds deterministic fixtures in slot DB for graphql-discussions HTTP parity tests.

require "json"

tag = "gqldisc_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user(root, name, email, null_short_name: false)
  u = User.create!(name:, short_name: name, sortable_name: name)
  u.update_column(:short_name, nil) if null_short_name
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Disc Teacher", "#{tag}_teacher@example.com", null_short_name: true)
student, student_p = make_user(root, "Disc Student", "#{tag}_student@example.com")
student2, student2_p = make_user(root, "Disc Student 2", "#{tag}_student2@example.com")
outsider, outsider_p = make_user(root, "Disc Outsider", "#{tag}_outsider@example.com")

course = root.courses.create!(name: "GraphQL Discussions Course", workflow_state: "available")
section_a = course.course_sections.create!(name: "Section A")
section_b = course.course_sections.create!(name: "Section B")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active", section: section_a)
course.enroll_student(student2, enrollment_state: "active", section: section_b)

ag1 = course.assignment_groups.create!(name: "Discussions", position: 1)

# 1. Standard threaded ungraded discussion with root entries, subentries, nested subentry, quoted entry, deleted entry
d_basic = course.discussion_topics.create!(
  title: "Basic Discussion",
  message: "<p>Welcome to the discussion</p>",
  user: teacher,
  discussion_type: "threaded",
  allow_rating: true,
  workflow_state: "active"
)
e1 = d_basic.discussion_entries.create!(user: teacher, message: "<p>Teacher root post</p>")
e2 = d_basic.discussion_entries.create!(user: student, message: "<p>Student root post</p>")
e3 = d_basic.discussion_entries.create!(
  user: student,
  message: "<p>Reply to teacher</p>",
  parent_id: e1.id,
  root_entry_id: e1.id,
  quoted_entry_id: e1.id
)
e4 = d_basic.discussion_entries.create!(
  user: teacher,
  message: "<p>Nested reply to student</p>",
  parent_id: e3.id,
  root_entry_id: e1.id
)
e5 = d_basic.discussion_entries.create!(user: student2, message: "<p>Deleted post</p>")
e5.destroy

# Attachment with usage_rights on d_basic (tests EditV2Attachment & DiscussionPostAttachment)
att_folder = Folder.root_folders(course).first || course.folders.create!(name: "course files", workflow_state: "visible")
att = course.attachments.create!(
  filename: "notes.txt",
  display_name: "Lecture Notes.txt",
  content_type: "text/plain",
  size: 128,
  folder: att_folder,
  user: teacher,
  workflow_state: "active"
)
ur = course.usage_rights.create!(
  use_justification: "creative_commons",
  legal_copyright: "(C) 2026 Test Corp",
  license: "cc_by_nd"
)
att.update!(usage_rights: ur)
d_basic.update!(attachment: att)

# Mark e1 read & rated by student
e1.change_read_state("read", student, forced: true)
e1.change_rating(1, student)

# 2. Graded discussion with assignment
d_graded = course.discussion_topics.create!(
  title: "Graded Discussion",
  message: "<p>Graded prompt</p>",
  user: teacher,
  discussion_type: "threaded",
  workflow_state: "active",
  assignment: course.assignments.create!(
    title: "Graded Discussion",
    assignment_group: ag1,
    points_possible: 25.0,
    grading_type: "points",
    submission_types: "discussion_topic",
    workflow_state: "published",
    due_at: Time.utc(2026, 12, 15, 23, 59, 0)
  )
)

# 3. Unpublished discussion (student must be refused -> null!)
d_unpub = course.discussion_topics.create!(
  title: "Draft Discussion",
  message: "<p>Secret draft</p>",
  user: teacher,
  workflow_state: "unpublished"
)

# 4. Announcement
ann = course.announcements.create!(
  title: "Course Announcement",
  message: "<p>Important update</p>",
  user: teacher
)

# 5. Require initial post discussion (student has NOT posted yet, teacher can still see)
d_initial = course.discussion_topics.create!(
  title: "Initial Post Required",
  message: "<p>Post before viewing</p>",
  user: teacher,
  require_initial_post: true,
  workflow_state: "active"
)
d_initial.discussion_entries.create!(user: teacher, message: "<p>Hidden until student posts</p>")

# 6. Group discussion (root + child topics)
gc = course.group_categories.create!(name: "Discussion Groups")
g1 = gc.groups.create!(name: "Alpha Group", context: course)
g2 = gc.groups.create!(name: "Beta Group", context: course)
g1.add_user(student)
g2.add_user(student2)
d_group_root = course.discussion_topics.create!(
  title: "Group Discussion",
  message: "<p>Discuss in your groups</p>",
  user: teacher,
  group_category: gc,
  workflow_state: "active"
)
d_group_root.child_topics.reload
d_group_child = d_group_root.child_topics.find_by!(context_id: g1.id)

# 7. Section-specific discussion
d_section = course.discussion_topics.create!(
  title: "Section A Discussion",
  message: "<p>Only Section A</p>",
  user: teacher,
  is_section_specific: true,
  course_sections: [section_a],
  workflow_state: "active"
)

puts JSON.pretty_generate(
  root_account_id: root.id,
  teacher_id: teacher.id,
  teacher_pseudonym_id: teacher_p.id,
  student_id: student.id,
  student_pseudonym_id: student_p.id,
  student2_id: student2.id,
  student2_pseudonym_id: student2_p.id,
  outsider_id: outsider.id,
  outsider_pseudonym_id: outsider_p.id,
  course_id: course.id,
  d_basic_id: d_basic.id,
  d_graded_id: d_graded.id,
  d_unpub_id: d_unpub.id,
  ann_id: ann.id,
  d_initial_id: d_initial.id,
  d_group_root_id: d_group_root.id,
  d_group_child_id: d_group_child.id,
  d_section_id: d_section.id,
  e1_id: e1.id,
  e2_id: e2.id,
  e3_id: e3.id,
  e4_id: e4.id,
  e5_id: e5.id
)
