# frozen_string_literal: true
# Fixture data for Targets C (files create_success, quiz submission files,
# public_url.json?submission_id) and D (async conversation batch).

require "json"

account = Account.default
course = Course.create!(name: "CD Test Course", account: account)
course.offer!

def make_user(name)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(
    unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com",
    account: Account.default
  )
  [u, p]
end

teacher, teacher_p = make_user("CD Teacher")
student, student_p = make_user("CD Student")
student2, student2_p = make_user("CD Student2")
_outsider, outsider_p = make_user("CD Outsider")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")

# Quiz + submission for student (Target C: quiz submission self/files)
quiz = Quizzes::Quiz.create!(title: "Upload Quiz", context: course)
quiz.did_edit!
quiz.offer!
qsub = quiz.generate_submission(student)

# Assignment + submission + submitted attachment (Target C: public_url.json?submission_id)
assignment = course.assignments.create!(
  title: "Upload HW",
  submission_types: "online_upload",
  workflow_state: "published"
)
sub_att = student.attachments.create!(
  uploaded_data: StringIO.new("submission content"),
  filename: "hw.txt",
  display_name: "hw.txt",
  content_type: "text/plain"
)
sub = assignment.submit_homework(student, submission_type: "online_upload", attachments: [sub_att])

other_att = course.attachments.create!(
  uploaded_data: StringIO.new("course notes"),
  filename: "notes.txt",
  display_name: "notes.txt",
  content_type: "text/plain"
)

def make_pending(context:, user:, filename:, content_type:, bytes:)
  att = Attachment.create!(
    context: context,
    user: user,
    uploaded_data: StringIO.new(bytes),
    filename: filename,
    display_name: filename,
    content_type: content_type
  )
  att.update_columns(file_state: "deleted")
  att
end

# Separate pending pairs (a = rails, b = rust) because create_success mutates file_state -> available
cm_a = course.content_migrations.create!(
  migration_type: "canvas_cartridge_importer", user: teacher, workflow_state: "pre_processing"
)
cm_att_a = make_pending(context: cm_a, user: teacher, filename: "pkg.imscc", content_type: "application/zip", bytes: "zipbytes")
cm_b = course.content_migrations.create!(
  migration_type: "canvas_cartridge_importer", user: teacher, workflow_state: "pre_processing"
)
cm_att_b = make_pending(context: cm_b, user: teacher, filename: "pkg.imscc", content_type: "application/zip", bytes: "zipbytes")

sis_a = account.sis_batches.create!(user: teacher, workflow_state: "initializing")
sis_att_a = make_pending(context: sis_a, user: teacher, filename: "users.csv", content_type: "text/csv", bytes: "user_id,login_id\n")
sis_b = account.sis_batches.create!(user: teacher, workflow_state: "initializing")
sis_att_b = make_pending(context: sis_b, user: teacher, filename: "users.csv", content_type: "text/csv", bytes: "user_id,login_id\n")

qsub_att_a = make_pending(context: qsub, user: student, filename: "ans.txt", content_type: "text/plain", bytes: "42")
qsub_att_b = make_pending(context: qsub, user: student, filename: "ans.txt", content_type: "text/plain", bytes: "42")

puts({
  course: course.id,
  quiz: quiz.id,
  qsub: qsub.id,
  sub: sub.id,
  sub_att: sub_att.id,
  other_att: other_att.id,
  cm_att_a: cm_att_a.id, cm_uuid_a: cm_att_a.uuid,
  cm_att_b: cm_att_b.id, cm_uuid_b: cm_att_b.uuid,
  sis_att_a: sis_att_a.id, sis_uuid_a: sis_att_a.uuid,
  sis_att_b: sis_att_b.id, sis_uuid_b: sis_att_b.uuid,
  qsub_att_a: qsub_att_a.id, qsub_uuid_a: qsub_att_a.uuid,
  qsub_att_b: qsub_att_b.id, qsub_uuid_b: qsub_att_b.uuid,
  teacher: teacher.id,
  teacher_p: teacher_p.id,
  student: student.id,
  student_p: student_p.id,
  student2: student2.id,
  student2_p: student2_p.id,
  outsider_p: outsider_p.id,
}.to_json)
