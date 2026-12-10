# frozen_string_literal: true

require "json"
PluginSetting.delete_all
root = Account.default
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(
    unique_id: "#{name.downcase.tr(" ", "_")}#{u.id}@x.com",
    password: "asdfasdf1",
    password_confirmation: "asdfasdf1",
    account: root
  )
  [u, p]
end
teacher, tp = mk.call("W21 Teacher")
student, sp = mk.call("W21 Student")
student2, sp2 = mk.call("W21 Student2")
other, op = mk.call("W21 Other")
admin, ap = mk.call("W21 Admin")
root.account_users.create!(user: admin)

course = Course.create!(name: "W21 Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
root_folder = Folder.root_folders(course).first

pdf = course.attachments.create!(
  uploaded_data: StringIO.new("%PDF-1.4 w21"),
  filename: "w21.pdf",
  folder: root_folder,
  display_name: "w21.pdf",
  content_type: "application/pdf"
)
png = course.attachments.create!(
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\nw21"),
  filename: "w21.png",
  folder: root_folder,
  display_name: "w21.png",
  content_type: "image/png"
)
course_html = course.attachments.create!(
  uploaded_data: StringIO.new("<html><body>hi</body></html>"),
  filename: "course.html",
  folder: root_folder,
  display_name: "course.html",
  content_type: "text/html"
)
instfs_att = course.attachments.create!(
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\ninstfs"),
  filename: "instfs.png",
  folder: root_folder,
  display_name: "test my file? hai!&.png",
  content_type: "image/png"
)
instfs_att.update_columns(instfs_uuid: "11111111-2222-3333-4444-555555555555")

# Module with prerequisite locking a course file
mod1 = course.context_modules.create!(name: "Prereq Module", workflow_state: "active")
page1 = course.wiki_pages.create!(title: "Read Me", body: "hi", workflow_state: "active")
tag1 = mod1.add_item(type: "wiki_page", id: page1.id)
mod1.completion_requirements = [{ id: tag1.id, type: "must_view" }]
mod1.save!
mod2 = course.context_modules.create!(name: "Locked Module", workflow_state: "active")
mod2.prerequisites = [{ type: "context_module", id: mod1.id, name: mod1.name }]
mod2.save!
mod_folder = root_folder.sub_folders.create!(name: "ModFiles", context: course)
mod_pdf = course.attachments.create!(
  uploaded_data: StringIO.new("%PDF-1.4 mod"),
  filename: "mod.pdf",
  folder: mod_folder,
  display_name: "mod.pdf",
  content_type: "application/pdf"
)
mod2.add_item(type: "attachment", id: mod_pdf.id)
page1.context_module_action(student2, course, :read)

# User inline HTML file
user_root = Folder.root_folders(teacher).first
user_html = teacher.attachments.create!(
  uploaded_data: StringIO.new("<html><body>user</body></html>"),
  filename: "user.html",
  folder: user_root,
  display_name: "user.html",
  content_type: "text/html"
)
user_pdf = teacher.attachments.create!(
  uploaded_data: StringIO.new("%PDF-1.4 user"),
  filename: "user.pdf",
  folder: user_root,
  display_name: "user.pdf",
  content_type: "application/pdf"
)

# Public-to-auth course file
pub_course = Course.create!(name: "W21 Public Course", account: root, workflow_state: "available", is_public_to_auth_users: true)
pub_folder = Folder.root_folders(pub_course).first
pub_png = pub_course.attachments.create!(
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\npub"),
  filename: "pub.png",
  folder: pub_folder,
  display_name: "pub.png",
  content_type: "image/png"
)

# Assignment + attachment with context=Assignment + submission attachments
assignment = course.assignments.create!(
  title: "W21 Upload",
  submission_types: "online_upload",
  workflow_state: "published",
  points_possible: 10
)
assign_att = Attachment.create!(
  context: assignment,
  user: student,
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\nassign"),
  filename: "assign.png",
  display_name: "assign.png",
  content_type: "image/png"
)

# AssessmentQuestion attachment
bank = course.assessment_question_banks.create!(title: "W21 Bank")
aq = bank.assessment_questions.create!(question_data: { "question_name" => "Q1", "question_type" => "essay_question", "question_text" => "hi" })
aq_att = Attachment.create!(
  context: aq,
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\naq"),
  filename: "aq.png",
  display_name: "aq.png",
  content_type: "image/png"
)

sub_folder = Folder.root_folders(student).first.sub_folders.create!(
  name: "Submissions",
  context: student,
  submission_context_code: "course_#{course.id}"
)
sub_pdf = student.attachments.create!(
  uploaded_data: StringIO.new("%PDF-1.4 sub"),
  filename: "sub.pdf",
  folder: sub_folder,
  display_name: "sub.pdf",
  content_type: "application/pdf"
)
sub_png = student.attachments.create!(
  uploaded_data: StringIO.new("\x89PNG\r\n\x1a\nsub"),
  filename: "sub.png",
  folder: sub_folder,
  display_name: "sub.png",
  content_type: "image/png"
)
sub_bin = student.attachments.create!(
  uploaded_data: StringIO.new("\x00\x01\x02"),
  filename: "sub.bin",
  folder: sub_folder,
  display_name: "sub.bin",
  content_type: "application/octet-stream"
)
Canvadoc.create!(attachment: sub_pdf, document_id: "doc-w21-pdf-#{sub_pdf.id}", process_state: "done")
sub = assignment.submit_homework(student, submission_type: "online_upload", attachments: [sub_pdf, sub_png, sub_bin])

# JWTs (fixed clock 2026-05-04T12:00:00Z = 1777896000)
exp_ts = Time.utc(2026, 5, 4, 11, 0, 0)
valid_ts = Time.utc(2026, 5, 4, 12, 5, 0)
expired_sf = Canvas::Security.create_jwt(
  { user_id: teacher.global_id.to_s, fallback_url: "http://test.host/courses/#{course.id}/files/#{pdf.id}/download", jti: "00000000-0000-0000-0000-000000000001" },
  exp_ts, nil, :HS512
)
valid_sf = Canvas::Security.create_jwt(
  { user_id: other.global_id.to_s, jti: "00000000-0000-0000-0000-000000000002" },
  valid_ts, nil, :HS512
)
instfs_sf = Canvas::Security.create_jwt(
  { user_id: teacher.global_id.to_s, attachment_id: instfs_att.global_id.to_s, permission: %w[read download],
    fallback_url: "http://test.host/courses/#{course.id}/files/#{instfs_att.id}/download?inline=1",
    jti: "00000000-0000-0000-0000-000000000003" },
  valid_ts, nil, :HS512
)

puts JSON.generate(
  root: root.id,
  course: course.id,
  root_folder: root_folder.id,
  pdf: pdf.id,
  png: png.id,
  png_uuid: png.uuid,
  course_html: course_html.id,
  course_html_uuid: course_html.uuid,
  instfs_att: instfs_att.id,
  mod_pdf: mod_pdf.id,
  user_html: user_html.id,
  user_pdf: user_pdf.id,
  pub_course: pub_course.id,
  pub_png: pub_png.id,
  assignment: assignment.id,
  assign_att: assign_att.id,
  aq: aq.id,
  aq_att: aq_att.id,
  aq_att_uuid: aq_att.uuid,
  submission: sub.id,
  teacher: teacher.id,
  student: student.id,
  student2: student2.id,
  other: other.id,
  admin: admin.id,
  teacher_p: tp.id,
  student_p: sp.id,
  student2_p: sp2.id,
  other_p: op.id,
  admin_p: ap.id,
  expired_sf:,
  valid_sf:,
  instfs_sf:
)
