# frozen_string_literal: true

# Gate 1 seed for w20 files: courses, users and files for the routes this
# worker ported. Prints the ids as JSON (the last line).
require "json"
# a plugin setting another gate left (respondus' qti_converter) sends every
# course page to Rails
PluginSetting.delete_all
root = Account.default
site_admin = Account.site_admin
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}#{u.id}@x.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
  [u, p]
end
teacher, tp = mk.call("W20 Teacher")
student, sp = mk.call("W20 Student")
other, op = mk.call("W20 Other")
admin, ap = mk.call("W20 Admin")
root.account_users.create!(user: admin)
course = Course.create!(name: "W20 Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
hidden_tab = Course.create!(name: "W20 Hidden Files", account: root, workflow_state: "available")
hidden_tab.enroll_teacher(teacher, enrollment_state: "active")
hidden_tab.enroll_student(student, enrollment_state: "active")
hidden_tab.update!(tab_configuration: [{ "id" => Course::TAB_FILES, "hidden" => true }])
gone = Course.create!(name: "W20 Deleted", account: root, workflow_state: "available")
gone.enroll_teacher(teacher, enrollment_state: "active")
gone.destroy
cm = course.content_migrations.create!(user: teacher, migration_type: "common_cartridge_importer", workflow_state: "imported")
cm.add_issue("w20 issue", :todo)
root_folder = Folder.root_folders(course).first
locked_folder = root_folder.sub_folders.create!(name: "Locked Stuff", context: course, locked: true)
add = lambda do |name, folder, **attrs|
  course.attachments.create!(uploaded_data: StringIO.new("hello #{name}"), filename: "#{name}.txt", folder:, display_name: "#{name}.txt", **attrs)
end
plain = add.call("plain", root_folder)
manual = add.call("manual", root_folder, locked: true)
in_locked = add.call("inlocked", locked_folder)
future = add.call("future", root_folder, unlock_at: 2.years.from_now)
past = add.call("past", root_folder, lock_at: 2.years.ago)
pdf = course.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 w20"), filename: "w20.pdf", folder: root_folder, display_name: "w20.pdf", content_type: "application/pdf")
mod_unpub = course.context_modules.create!(name: "Draft <Mod>", workflow_state: "unpublished")
in_unpub = add.call("inunpub", root_folder)
mod_unpub.add_item(type: "attachment", id: in_unpub.id)
mod_future = course.context_modules.create!(name: "Later Mod", unlock_at: 1.year.from_now)
in_future = add.call("infuture", root_folder)
mod_future.add_item(type: "attachment", id: in_future.id)
[in_unpub, in_future].each { |a| a.update_columns(could_be_locked: true) }
media_att = add.call("media", root_folder)
media_att.update_columns(media_entry_id: "m-w20files", content_type: "video/mp4")
mo = MediaObject.create!(media_id: "m-w20files", context: course, attachment: media_att, media_type: "video", title: "w20 media")
blob = lambda do |h|
  json = h.to_json
  [json, Canvas::Security.hmac_sha1(json)]
end
gid = ->(u) { u.global_id }
cd = {
  teacher_ok: blob.call(attachment_id: pdf.id, user_id: gid.(teacher), type: "canvadoc"),
  teacher_missing: blob.call(attachment_id: 0, user_id: gid.(teacher), type: "canvadoc"),
  teacher_nil_att: blob.call(user_id: gid.(teacher), type: "canvadoc"),
  anon_ok: blob.call(attachment_id: pdf.id, user_id: nil, type: "canvadoc"),
  wrong_type: blob.call(attachment_id: pdf.id, user_id: gid.(teacher), type: "crocodoc"),
}
puts JSON.generate(
  root: root.id, course: course.id, hidden_tab: hidden_tab.id, gone: gone.id,
  teacher: teacher.id, teacher_p: tp.id, student_p: sp.id, other_p: op.id, admin_p: ap.id,
  cm: cm.id, plain: plain.id, manual: manual.id, in_locked: in_locked.id, future: future.id, past: past.id,
  pdf: pdf.id, in_unpub: in_unpub.id, in_future: in_future.id, media_att: media_att.id, mo: mo.media_id,
  cd: cd.transform_values { |(j, h)| { blob: j, hmac: h } }
)
