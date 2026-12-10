# frozen_string_literal: true

require "json"
PluginSetting.delete_all
root = Account.default
mk = lambda do |name, sis = nil|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(
    unique_id: "#{name.downcase.tr(" ", "_")}#{u.id}@x.com",
    password: "asdfasdf1",
    password_confirmation: "asdfasdf1",
    account: root,
    sis_user_id: sis
  )
  [u, p]
end
teacher, tp = mk.call("C3 Teacher")
teacher2, tp2 = mk.call("C3 Teacher2")
student, sp = mk.call("C3 Student", "c3-stu-#{Time.now.to_i}")
student2, sp2 = mk.call("C3 Student2", "c3-stu2-#{Time.now.to_i}")
other, op = mk.call("C3 Other", "c3-oth-#{Time.now.to_i}")

course = Course.create!(name: "C3 Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_teacher(teacher2, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
teacher.set_preference(:course_nicknames, course.id, "My C3 Nickname")

asg = course.assignments.create!(title: "C3 Assignment", workflow_state: "published", points_possible: 5)

# Seed a SentContentShare (with 1 receiver initially: student) + ReceivedContentShare
ce_share = course.content_exports.create!(
  user: teacher,
  export_type: ContentExport::COMMON_CARTRIDGE,
  workflow_state: "exported",
  settings: { selected_content: { assignments: [asg.id.to_s] } }
)
sent_share = teacher.sent_content_shares.create!(content_export: ce_share, name: asg.title, read_state: "read")
recv_share = sent_share.clone_for(student)

# Seed exports for exports_page.rs (1 exported with attachment, 1 expired, 1 running)
ce_att = course.attachments.create!(
  uploaded_data: StringIO.new("PK\x03\x04zip"),
  filename: "export.imscc",
  display_name: "export.imscc",
  content_type: "application/zip"
)
ce_done = course.content_exports.create!(
  user: teacher,
  export_type: ContentExport::COMMON_CARTRIDGE,
  workflow_state: "exported",
  attachment: ce_att,
  created_at: Time.utc(2026, 5, 3, 10, 0, 0)
)
ce_exp = course.content_exports.create!(
  user: teacher,
  export_type: ContentExport::COMMON_CARTRIDGE,
  workflow_state: "exported",
  attachment: ce_att,
  created_at: Time.utc(2026, 1, 1, 10, 0, 0)
)
ce_run = course.content_exports.create!(
  user: teacher,
  export_type: ContentExport::QTI,
  workflow_state: "exporting",
  created_at: Time.utc(2026, 5, 4, 11, 30, 0)
)

# Seed user_data export for user_exports_page.rs
u_att = student.attachments.create!(
  uploaded_data: StringIO.new("PK\x03\x04user"),
  filename: "subs.zip",
  display_name: "subs.zip",
  content_type: "application/zip"
)
u_ce = student.content_exports.create!(
  user: student,
  export_type: ContentExport::USER_DATA,
  workflow_state: "exported",
  attachment: u_att,
  created_at: Time.utc(2026, 5, 3, 15, 0, 0)
)

# Course copy migration + overview migration (blank qbank title + nil path_name attachment)
src_course = Course.create!(name: "C3 Source", account: root, workflow_state: "available")
src_course.enroll_teacher(teacher, enrollment_state: "active")
cc_mig = course.content_migrations.create!(
  user: teacher,
  migration_type: "course_copy_importer",
  source_course: src_course,
  workflow_state: "waiting_for_select"
)
overview_json = JSON.generate(
  assessment_question_banks: [{ migration_id: nil, title: "" }, { migration_id: nil, title: nil }],
  attachments: [{ migration_id: "att1", file_name: "loose.txt", path_name: "course files/loose.txt" }]
)
ov_att = course.attachments.create!(
  uploaded_data: StringIO.new(overview_json),
  filename: "overview.json",
  display_name: "overview.json",
  content_type: "application/json"
)
ov_mig = course.content_migrations.create!(
  user: teacher,
  migration_type: "common_cartridge_importer",
  overview_attachment: ov_att,
  workflow_state: "waiting_for_select"
)

# Tied folders for import_page.rs
rf = Folder.root_folders(course).first
f1 = rf.sub_folders.create!(name: "Same", context: course)
f2 = rf.sub_folders.create!(name: "Same", context: course)
Folder.where(id: [f1.id, f2.id]).update_all(position: 1, name: "Same")

puts JSON.generate(
  root: root.id,
  course: course.id,
  asg: asg.id,
  sent_share: sent_share.id,
  recv_share: recv_share.id,
  cc_mig: cc_mig.id,
  ov_mig: ov_mig.id,
  ce_done: ce_done.id,
  ce_exp: ce_exp.id,
  ce_run: ce_run.id,
  u_ce: u_ce.id,
  teacher: teacher.id,
  student: student.id,
  student2: student2.id,
  other: other.id,
  other_sis: op.sis_user_id,
  teacher_p: tp.id,
  teacher2_p: tp2.id,
  student_p: sp.id,
  student2_p: sp2.id,
  other_p: op.id
)
