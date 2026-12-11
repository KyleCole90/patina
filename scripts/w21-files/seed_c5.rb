# frozen_string_literal: true

# Gate 1 seed for Commit 5 (routes/files* fallback sweep).
require "json"
require "openssl"
require "stringio"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
Folder.reset_path_lookups!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(name: "Default Account")
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?

mk_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end
teacher, teacher_p = mk_user.call("Teacher")
student, student_p = mk_user.call("Student")

course = Course.create!(name: "Files C5 Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

# Course with NO root folder (tests media_objects#index root folder creation)
course_nofolder = Course.create!(name: "No Folder Course", account: root, workflow_state: "available")
course_nofolder.enroll_teacher(teacher, enrollment_state: "active")

# Group for inline_view group access log
gc = GroupCategory.create!(name: "GC", context: course)
group = Group.create!(name: "G1", context: course, group_category: gc)
group.add_user(teacher)

# Course file in module + text/html for inline redirect + module_item_id
mod = course.context_modules.create!(name: "Mod 1", workflow_state: "active")
cfile = Attachment.create!(
  context: course,
  filename: "hello.txt",
  display_name: "hello.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("hello world")
)
mtag = mod.add_item(type: "attachment", id: cfile.id)

# Group file
gfile = Attachment.create!(
  context: group,
  filename: "gdoc.pdf",
  display_name: "gdoc.pdf",
  content_type: "application/pdf",
  uploaded_data: StringIO.new("%PDF-1.4\n")
)

# User media file (video/mp4) for file_preview user media page
umedia = Attachment.create!(
  context: teacher,
  filename: "clip.mp4",
  display_name: "clip.mp4",
  content_type: "video/mp4",
  uploaded_data: StringIO.new("\x00\x00\x00\x18ftypmp42")
)

# User locked file for show_json unauthorized
ulocked = Attachment.create!(
  context: teacher,
  filename: "secret.pdf",
  display_name: "secret.pdf",
  content_type: "application/pdf",
  locked: true,
  uploaded_data: StringIO.new("%PDF-1.4\n")
)

# Deleted folder + normal folder for web folders#update/create/destroy
sub_folder = Folder.create!(name: "Sub", context: course, parent_folder: Folder.root_folders(course).first)
del_folder = Folder.create!(name: "Gone", context: course, parent_folder: Folder.root_folders(course).first)
del_folder.destroy

# ContentMigration attachment for reset_verifier unsupported context & public_url
cm = ContentMigration.create!(context: course, user: teacher)
cm_att = Attachment.create!(
  context: cm,
  filename: "mig.zip",
  display_name: "mig.zip",
  content_type: "application/zip",
  uploaded_data: StringIO.new("PK\x03\x04dummy")
)

# Published assignment + submission without annotatable_attachment_id + with annotatable_attachment_id
asg_no_ann = course.assignments.create!(title: "No Ann", workflow_state: "published", submission_types: "online_text_entry")
sub_no_ann = asg_no_ann.submit_homework(student, submission_type: "online_text_entry", body: "hi")
asg_ann = course.assignments.create!(title: "With Ann", workflow_state: "published", submission_types: "student_annotation", annotatable_attachment: cfile)
sub_ann = asg_ann.submissions.find_by!(user: student)
sub_ann.update!(submission_type: "student_annotation", workflow_state: "submitted", attempt: 1)

# Signed canvadoc_session blobs for show edge cases
key = Canvas::Security.encryption_key
sign = ->(blob) { [OpenSSL::HMAC.hexdigest("SHA1", key, blob), blob] }
bad_json_hmac, bad_json_blob = sign.call("[1,2,3]")
float_uid_hmac, float_uid_blob = sign.call(%({"user_id":#{teacher.global_id}.0,"type":"canvadoc","attachment_id":999999}))
str_att_hmac, str_att_blob = sign.call(%({"user_id":#{teacher.global_id},"type":"canvadoc","attachment_id":"#{cfile.id}"}))

puts JSON.generate({
  root: root.id,
  teacher: teacher.id, teacher_p: teacher_p.id, teacher_uuid: teacher.uuid,
  student: student.id, student_p: student_p.id,
  course: course.id, course_nofolder: course_nofolder.id,
  group: group.id,
  cfile: cfile.id, cfile_uuid: cfile.uuid, mtag: mtag.id,
  gfile: gfile.id,
  umedia: umedia.id, ulocked: ulocked.id,
  sub_folder: sub_folder.id, del_folder: del_folder.id,
  cm_att: cm_att.id,
  sub_no_ann: sub_no_ann.id, sub_ann: sub_ann.id,
  bad_json_hmac:, bad_json_blob:,
  float_uid_hmac:, float_uid_blob:,
  str_att_hmac:, str_att_blob:,
})
