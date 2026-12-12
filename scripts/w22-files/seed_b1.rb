# frozen_string_literal: true

# Gate 1 seed for w22 files batch 1: file previews, files#show deleted /
# processing / media, files#update and files#images refusals, media sources.
require "json"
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
other, other_p = mk_user.call("Other")

course = Course.create!(name: "Files B1 Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

mk = lambda do |ctx, name, ct, data = "data", **attrs|
  a = Attachment.create!(context: ctx, filename: name, display_name: name, content_type: ct,
                         uploaded_data: StringIO.new(data), user: teacher)
  a.update_columns(attrs) unless attrs.empty?
  a
end

zip = mk.call(course, "bundle.zip", "application/zip", "PK\x03\x04zip")
hidden = mk.call(course, "hidden.zip", "application/zip", "PK", file_state: "hidden")
future = mk.call(course, "future.zip", "application/zip", "PK", unlock_at: Time.utc(2026, 6, 1, 15, 30))
past = mk.call(course, "past.zip", "application/zip", "PK", lock_at: Time.utc(2026, 4, 1, 9))
locked = mk.call(course, "locked.zip", "application/zip", "PK", locked: true)
lfolder = Folder.create!(name: "Locked Folder", context: course, parent_folder: Folder.root_folders(course).first, locked: true)
in_lfolder = mk.call(course, "infolder.zip", "application/zip", "PK")
in_lfolder.update!(folder: lfolder)
bin = Folder.create!(name: "Bin", context: course, parent_folder: Folder.root_folders(course).first)
deleted = mk.call(course, "gone.pdf", "application/pdf", "%PDF-1.4\n")
deleted.update!(folder: bin)
deleted.destroy
# the same path again: `attachment_or_replacement` finds the live one
replaced = mk.call(course, "again.pdf", "application/pdf", "%PDF-1.4\n")
replaced.destroy
mk.call(course, "again.pdf", "application/pdf", "%PDF-1.4\n")
processing = mk.call(course, "proc.pdf", "application/pdf", "%PDF-1.4\n", workflow_state: "processing")
video = mk.call(course, "clip.mp4", "video/mp4", "\x00\x00\x00\x18ftypmp42", media_entry_id: "m-vid1")
mo = MediaObject.create!(media_id: "m-vid1", media_type: "video", title: "clip", context: course, user: teacher, attachment_id: video.id)
maybe = mk.call(course, "maybe.mp4", "video/mp4", "\x00\x00\x00\x18ftypmp42", media_entry_id: "maybe")
nofile_folder = Folder.create!(name: "Nope", context: course, parent_folder: Folder.root_folders(course).first)

udeleted = mk.call(teacher, "mine.pdf", "application/pdf", "%PDF-1.4\n")
udeleted.destroy
umedia = mk.call(teacher, "u.mp4", "video/mp4", "\x00\x00\x00\x18ftypmp42", media_entry_id: "m-uvid")
MediaObject.create!(media_id: "m-uvid", media_type: "video", title: "u", context: teacher, user: teacher, attachment_id: umedia.id)
uproc = mk.call(teacher, "uproc.pdf", "application/pdf", "%PDF-1.4\n", workflow_state: "pending_upload")
uzip = mk.call(teacher, "u.zip", "application/zip", "PK")
ulocked = mk.call(teacher, "ulocked.zip", "application/zip", "PK", locked: true)

track = mo.media_tracks.create!(user: teacher, locale: "fr", kind: "subtitles", content: "1\n00:00:01,000 --> 00:00:02,000\nbonjour\n")

unsafe_track = mo.media_tracks.create!(user: teacher, locale: "es", kind: "subtitles", content: "original")
unsafe_track.update_column(:content, %(<tt xmlns="unsafe">))
puts JSON.generate({
  root: root.id,
  teacher: teacher.id, teacher_p: teacher_p.id,
  student: student.id, student_p: student_p.id,
  other: other.id, other_p: other_p.id,
  course: course.id,
  zip: zip.id, hidden: hidden.id, future: future.id, past: past.id, locked: locked.id, in_lfolder: in_lfolder.id,
  deleted: deleted.id, replaced: replaced.id, processing: processing.id, video: video.id, maybe: maybe.id,
  udeleted: udeleted.id, umedia: umedia.id, uproc: uproc.id, uzip: uzip.id, ulocked: ulocked.id,
  video_uuid: video.uuid, unsafe_track: unsafe_track.id,
  mo: mo.media_id, track: track.id, nofile_folder: nofile_folder.id,
  croot: Folder.root_folders(course).first.id, bin: bin.id,
})
