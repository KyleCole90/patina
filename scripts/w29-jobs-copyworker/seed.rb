# frozen_string_literal: true
# Seeds one Gate 1 case for w29-jobs-copyworker in canvas_test_3.
# Usage: bundle exec rails runner rust/scripts/w29-jobs-copyworker/seed.rb <case_name>
require "json"

case_name = ARGV[0] || raise("missing case_name")
frozen_now = Time.utc(2026, 12, 17, 12, 0, 0)

Timecop.freeze(frozen_now) do
# Ensure dummy root account + default account
Account.ensure_dummy_root_account
account = Account.default
course = account.courses.create!(name: "CopyWorker Gate Course", workflow_state: "available")
student = User.create!(name: "Student One")
student.communication_channels.create!(path: "student@example.test", path_type: "email", workflow_state: "active")
course.enroll_student(student, enrollment_state: "active")
folder = Folder.assert_path("uploads", course)
assignment = course.assignments.create!(
  title: "Upload Assignment",
  submission_types: "online_upload",
  workflow_state: "published",
  points_possible: 10
)

def make_pending_attachment(context, user, folder, filename, content_type, now)
  att = context.attachments.new(
    user:,
    folder:,
    filename:,
    display_name: filename,
    content_type:,
    file_state: "deleted",
    workflow_state: "unattached"
  )
  att.created_at = now
  att.updated_at = now
  att.modified_at = now
  att.save!
  att
end

def make_progress(context, user, now)
  prog = Progress.new(context:, user:, tag: :upload_via_url)
  prog.created_at = now
  prog.updated_at = now
  prog.reset!
  prog
end

existing_att = nil
submit_assignment = false
eula = nil
comment = nil
check_quota = true
dup_handling = "overwrite"

case case_name
when "copy_success"
  att = make_pending_attachment(course, student, folder, "delete.png", "image/png", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/images/delete.png"
when "copy_redirect"
  att = make_pending_attachment(course, student, folder, "hello.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/redir1"
when "copy_overwrite_dup"
  existing_att = Attachment.create!(folder:, context: course, user: student, filename: "test.txt", uploaded_data: StringIO.new("first"))
  att = make_pending_attachment(course, student, folder, "test.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/test"
  dup_handling = "overwrite"
when "copy_rename_dup"
  existing_att = Attachment.create!(folder:, context: course, user: student, filename: "test.txt", uploaded_data: StringIO.new("first"))
  att = make_pending_attachment(course, student, folder, "test.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/test"
  dup_handling = "rename"
when "copy_over_quota"
  course.update!(storage_quota: 1024)
  att = make_pending_attachment(course, student, folder, "big.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/big"
when "copy_404"
  att = make_pending_attachment(course, student, folder, "missing.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/missing"
when "copy_too_many_redirects"
  att = make_pending_attachment(course, student, folder, "loop.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://files.fake.test/loop"
when "copy_malformed_url"
  att = make_pending_attachment(course, student, folder, "delete.png", "image/png", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = '#@$YA#Y#AGWREG'
when "copy_relative_url"
  att = make_pending_attachment(course, student, folder, "delete.png", "image/png", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "/images/delete.png"
when "copy_ssrf_blocked"
  att = make_pending_attachment(course, student, folder, "secret.txt", "text/plain", frozen_now)
  prog = make_progress(student, student, frozen_now)
  url = "http://127.0.0.1/secret"
when "submit_success"
  sub_folder = student.submissions_folder(course)
  att = make_pending_attachment(student, student, sub_folder, "essay.txt", "text/plain", frozen_now)
  prog = make_progress(assignment, student, frozen_now)
  url = "http://files.fake.test/essay.txt"
  submit_assignment = true
  eula = "1522419910"
  comment = "here is my essay"
  check_quota = false
when "submit_failure"
  sub_folder = student.submissions_folder(course)
  att = make_pending_attachment(student, student, sub_folder, "missing.txt", "text/plain", frozen_now)
  prog = make_progress(assignment, student, frozen_now)
  url = "http://files.fake.test/missing"
  submit_assignment = true
  eula = "1522419910"
  comment = "will fail"
  check_quota = false
when "submit_failure_no_email"
  student.communication_channels.delete_all
  student.clear_email_cache!
  sub_folder = student.submissions_folder(course)
  att = make_pending_attachment(student, student, sub_folder, "missing.txt", "text/plain", frozen_now)
  prog = make_progress(assignment, student, frozen_now)
  url = "http://files.fake.test/missing"
  submit_assignment = true
  eula = "1522419910"
  comment = "will fail no email"
  check_quota = false
else
  raise "unknown case: #{case_name}"
end

# Clear any background jobs generated during fixture setup so only our worker job is queued
Delayed::Job.delete_all

executor = Services::SubmitHomeworkService.create_clone_url_executor(
  url, dup_handling, check_quota, progress: prog
)
Services::SubmitHomeworkService.submit_job(
  att, prog, eula, comment, executor, submit_assignment
)
job = Delayed::Job.order(:id).last!

puts JSON.generate({
  case: case_name,
  job_id: job.id,
  job_tag: job.tag,
  attachment_id: att.id,
  progress_id: prog.id,
  existing_att_id: existing_att&.id,
  course_id: course.id,
  assignment_id: assignment.id,
  user_id: student.id
})
end
