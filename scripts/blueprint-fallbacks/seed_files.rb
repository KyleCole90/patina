# frozen_string_literal: true

# Seeds canvas_test_4 for Area A (files, folders, media_objects, media_tracks blueprint fallbacks).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

site_admin = Account.site_admin(force_create: true)
site_admin.enable_feature!(:files_a11y_rewrite)
root = Account.default(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
dev_key = DeveloperKey.default

def make_user(root, dev_key, name)
  u = User.create!(name:, sortable_name: name, short_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", "")}@example.com",
                           password: "password123", password_confirmation: "password123", workflow_state: "active")
  [u, u.access_tokens.create!(purpose: "bp", root_account: root, developer_key: dev_key).full_token, p.id]
end

admin, admin_tok, admin_p = make_user(root, dev_key, "Admin")
root.account_users.create!(user: admin)
teacher, teacher_tok, teacher_p = make_user(root, dev_key, "Teacher")
student, student_tok, student_p = make_user(root, dev_key, "Student")
outsider, outsider_tok, outsider_p = make_user(root, dev_key, "Outsider")

term = root.enrollment_terms.create!(name: "T", workflow_state: "active")
master = root.courses.create!(name: "Master", workflow_state: "available", enrollment_term: term)
child = root.courses.create!(name: "Child", workflow_state: "available", enrollment_term: term)
other = root.courses.create!(name: "Other", workflow_state: "available", enrollment_term: term)

master.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_student(student, enrollment_state: "active")
other.enroll_teacher(outsider, enrollment_state: "active")

tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
sub = tpl.add_child_course!(child)

# Helper to create an attachment in a course folder
def make_att(course, folder, name, content_type, data, media_entry_id: nil)
  att = course.attachments.create!(
    folder:,
    display_name: name,
    filename: name,
    content_type:,
    file_state: "available",
    workflow_state: "active",
    uploaded_data: StringIO.new(data),
    media_entry_id:
  )
  att
end

def link_bp(tpl, sub, master_obj, child_obj, restrictions)
  mct = tpl.content_tag_for(master_obj)
  mct.update!(restrictions:)
  child_obj.update_columns(migration_id: mct.migration_id)
  cct = sub.content_tag_for(child_obj)
  [mct, cct]
end

m_root = Folder.root_folders(master).first
c_root = Folder.root_folders(child).first

# Master & child folders
f_locked_parent = child.folders.create!(name: "LockedParent", parent_folder: c_root)
f_locked_sub = child.folders.create!(name: "LockedSub", parent_folder: f_locked_parent)
f_unlocked = child.folders.create!(name: "UnlockedFolder", parent_folder: c_root)
f_empty = child.folders.create!(name: "EmptyFolder", parent_folder: c_root)

# Regular files: locked, unlocked, non-blueprint
m_att_locked = make_att(master, m_root, "locked.txt", "text/plain", "locked data")
c_att_locked = make_att(child, f_locked_sub, "locked.txt", "text/plain", "locked data")
link_bp(tpl, sub, m_att_locked, c_att_locked, { content: true })

m_att_unlocked = make_att(master, m_root, "unlocked.txt", "text/plain", "unlocked data")
c_att_unlocked = make_att(child, f_unlocked, "unlocked.txt", "text/plain", "unlocked data")
link_bp(tpl, sub, m_att_unlocked, c_att_unlocked, {})

# Media files (video/mp4) for file_preview + media_objects + media_tracks
m_vid_locked = make_att(master, m_root, "vid_locked.mp4", "video/mp4", "fakevideo", media_entry_id: "m-locked-1")
c_vid_locked = make_att(child, f_locked_sub, "vid_locked.mp4", "video/mp4", "fakevideo", media_entry_id: "m-locked-1")
link_bp(tpl, sub, m_vid_locked, c_vid_locked, { content: true })
mo_locked = MediaObject.create!(media_id: "m-locked-1", media_type: "video", title: "Locked Video",
                                attachment: c_vid_locked, user: teacher, context: child)
mt_locked_en = MediaTrack.new(media_object: mo_locked, attachment: c_vid_locked, user: teacher,
                              kind: "subtitles", locale: "en", content: "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHi")
mt_locked_en.skip_downstream_changes!
mt_locked_en.save!
mt_locked_es = MediaTrack.new(media_object: mo_locked, attachment: c_vid_locked, user: teacher,
                              kind: "subtitles", locale: "es", content: "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHola")
mt_locked_es.skip_downstream_changes!
mt_locked_es.save!

m_vid_unlocked = make_att(master, m_root, "vid_unlocked.mp4", "video/mp4", "fakevideo2", media_entry_id: "m-unlocked-1")
c_vid_unlocked = make_att(child, f_unlocked, "vid_unlocked.mp4", "video/mp4", "fakevideo2", media_entry_id: "m-unlocked-1")
link_bp(tpl, sub, m_vid_unlocked, c_vid_unlocked, {})
mo_unlocked = MediaObject.create!(media_id: "m-unlocked-1", media_type: "video", title: "Unlocked Video",
                                  attachment: c_vid_unlocked, user: teacher, context: child)
mt_unlocked_en = MediaTrack.new(media_object: mo_unlocked, attachment: c_vid_unlocked, user: teacher,
                                kind: "subtitles", locale: "en", content: "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHi")
mt_unlocked_en.skip_downstream_changes!
mt_unlocked_en.save!
mt_unlocked_es = MediaTrack.new(media_object: mo_unlocked, attachment: c_vid_unlocked, user: teacher,
                                kind: "subtitles", locale: "es", content: "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHola")
mt_unlocked_es.skip_downstream_changes!
mt_unlocked_es.save!

# Separate unlocked child attachment specifically for file delete test
m_att_del = make_att(master, m_root, "del_me.txt", "text/plain", "delete me")
c_att_del = make_att(child, c_root, "del_me.txt", "text/plain", "delete me")
link_bp(tpl, sub, m_att_del, c_att_del, {})

# Separate unlocked folder with unlocked child file for force-delete test
f_del_unlocked = child.folders.create!(name: "DelUnlocked", parent_folder: c_root)
m_att_fdel = make_att(master, m_root, "fdel.txt", "text/plain", "folder del")
c_att_fdel = make_att(child, f_del_unlocked, "fdel.txt", "text/plain", "folder del")
link_bp(tpl, sub, m_att_fdel, c_att_fdel, {})

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  m_root_id: m_root.id,
  c_root_id: c_root.id,
  f_locked_parent_id: f_locked_parent.id,
  f_locked_sub_id: f_locked_sub.id,
  f_unlocked_id: f_unlocked.id,
  f_empty_id: f_empty.id,
  f_del_unlocked_id: f_del_unlocked.id,
  c_att_locked_id: c_att_locked.id,
  c_att_unlocked_id: c_att_unlocked.id,
  c_att_del_id: c_att_del.id,
  c_vid_locked_id: c_vid_locked.id,
  c_vid_unlocked_id: c_vid_unlocked.id,
  mo_locked_mid: mo_locked.media_id,
  mo_unlocked_mid: mo_unlocked.media_id,
  mt_locked_en_id: mt_locked_en.id,
  mt_unlocked_en_id: mt_unlocked_en.id,
  mt_unlocked_es_id: mt_unlocked_es.id,
})
