# frozen_string_literal: true

require "json"
require "stringio"

raise "gate requires slot 13" unless ActiveRecord::Base.connection.current_database == "canvas_test_13"
root = Account.default
plugin = PluginSetting.find_or_initialize_by(name: "asset_user_access_logs")
plugin.settings = { max_log_ids: Array.new(7, 0), write_path: "log" }
plugin.save!
make_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "preview#{u.id}@example.com",
                           password: "pass12345", password_confirmation: "pass12345")
  [u, p]
end
admin, ap = make_user.call("Admin")
root.account_users.create!(user: admin)
teacher, tp = make_user.call("Teacher")
student, sp = make_user.call("Student")
other, op = make_user.call("Outsider")
course = Course.create!(name: "Previews", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
assignment = course.assignments.create!(title: "Upload", submission_types: "online_upload", workflow_state: "published")
make_pdf = lambda do |ctx, name|
  ctx.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 test"), filename: name, display_name: name,
                          user: student, folder: Folder.root_folders(ctx).first, content_type: "application/pdf")
end
pdf = make_pdf.call(course, "reading.pdf")
linked = make_pdf.call(course, "linked.pdf")
linked.update_columns(instfs_uuid: "11111111-2222-3333-4444-555555555555")
unit = course.context_modules.create!(name: "Reading", workflow_state: "active")
tag = unit.add_item(type: "attachment", id: pdf.id)
unit.update!(completion_requirements: [{ id: tag.id, type: "must_view" }])
submission = assignment.submit_homework(student, submission_type: "online_upload", attachments: [make_pdf.call(student, "submission.pdf")])
upload = submission.attachments.first
raise "missing submission association" unless upload.assignment_submissions.exists?
own = make_pdf.call(student, "own.pdf")
[upload, own].each do |file|
  AssetUserAccess.log(student, student, { code: file.asset_string, asset_for_root_account_id: file,
                                         category: "files", group_code: "files", membership_type: "User" })
end
def pending_media(ctx, name)
  file = ctx.attachments.create!(uploaded_data: StringIO.new("media"), filename: name, display_name: name,
                                 folder: Folder.root_folders(ctx).first, content_type: "video/mp4")
  file.update_columns(media_entry_id: "maybe", file_state: "available", workflow_state: "processed")
  file
end
video = pending_media(course, "clip.mp4")
user_video = pending_media(student, "mine.mp4")
pending = pending_media(course, "pending.mp4")
Progress.create!(context: pending, tag: "add_media_files", workflow_state: "running")
finished = pending_media(course, "retry.mp4")
Progress.create!(context: finished, tag: "add_media_files", workflow_state: "failed", completion: 0.5)
deleted = make_pdf.call(course, "deleted.pdf")
deleted.destroy
student.update_columns(avatar_image_source: "attachment", avatar_image_url: "/users/#{student.id}/files/#{own.id}/download")
root.enable_feature!(:file_association_access)
comment = make_pdf.call(course, "comment.pdf")
comment.update_columns(context_type: "Assignment", context_id: assignment.id, folder_id: nil, user_id: teacher.id)
submission.add_comment(author: teacher, comment: "Feedback", attachments: [comment.reload])
private_note = make_pdf.call(course, "private.pdf")
private_note.update_columns(context_type: "Assignment", context_id: assignment.id, folder_id: nil, user_id: teacher.id)
bank = course.assessment_question_banks.create!(title: "Files")
question = bank.assessment_questions.create!(question_data: { "name" => "Test", "question_text" => "Question",
                                                             "answers" => [{ "id" => 1 }, { "id" => 2 }] }, updating_user: teacher)
quiz = course.quizzes.create!(title: "File quiz")
AssessmentQuestion.find_or_create_quiz_questions([question], quiz.id, nil)
quiz.publish!
question_file = make_pdf.call(course, "question.pdf")
question_file.update_columns(context_type: "AssessmentQuestion", context_id: question.id, folder_id: nil, user_id: teacher.id)
AttachmentAssociation.create!(attachment: own, context: assignment, user: student, root_account_id: root.id)
verifier = Attachments::Verification.new(own)
tokens = {
  owner: verifier.verifier_for_user(student),
  other: verifier.verifier_for_user(other),
  public: verifier.verifier_for_user(nil),
  expired: verifier.verifier_for_user(nil, expires: Time.utc(2024)),
  mismatch: Attachments::Verification.new(pdf).verifier_for_user(nil),
  not_an_asset: verifier.verifier_for_user(teacher, context: course.asset_string, permission_map_id: :r_rd),
  mapped: verifier.verifier_for_user(teacher, context: assignment.asset_string, permission_map_id: :r_rd),
  denied: verifier.verifier_for_user(other, context: assignment.asset_string, permission_map_id: :r_rd)
}
root.enable_feature!(:horizon_course_setting)
career = Course.create!(account: root, name: "Career", workflow_state: "available", horizon_course: true)
career.enroll_teacher(teacher, enrollment_state: "active")
career.enroll_student(student, enrollment_state: "active")
career.update_column(:horizon_course, true)
raise "expected Horizon course" unless career.reload.horizon_course?
timed = make_pdf.call(career, "timed.pdf")
untimed = make_pdf.call(career, "untimed.pdf")
duration = timed.create_estimated_duration!(minutes: 5)
puts JSON.generate(admin_p: ap.id, career: career.id, timed: timed.id, untimed: untimed.id, duration: duration.id, tokens:, comment: comment.id, private_note: private_note.id, question_file: question_file.id, root: root.id, teacher: teacher.id, teacher_uuid: teacher.uuid, teacher_p: tp.id, student_p: sp.id, other_p: op.id,
                   linked: linked.id, video: video.id, user_video: user_video.id, pending: pending.id, finished: finished.id,
                   course: course.id, student: student.id, own: own.id, assignment: assignment.id, pdf: pdf.id, upload: upload.id, deleted: deleted.id)
