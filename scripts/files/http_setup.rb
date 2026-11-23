# Runs under `rails runner` (test env) for http_diff.py on slot 8.
# Empties the slot's DB, builds courses, groups, users, folders, usage rights,
# and local-stored attachments, and prints IDs and tokens as JSON.
require "json"
require "fileutils"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

root = Account.default
out = {}

def make_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, u.access_tokens.create!(purpose: "test").full_token, p.id]
end

users = {}
%w[admin teacher student outsider].each do |n|
  u, tok, pid = make_user(n)
  users[n] = u
  out[n] = tok
  out["#{n}_pseudonym"] = pid
  out["#{n}_id"] = u.id
end
root.account_users.create!(user: users["admin"])

c_pub = root.courses.create!(name: "Files Course")
c_pub.offer!
c_pub.enroll_teacher(users["teacher"]).accept!
c_pub.enroll_student(users["student"]).accept!

c_ur = root.courses.create!(name: "Copyright Course")
c_ur.offer!
c_ur.settings = { usage_rights_required: true }
c_ur.save!
c_ur.enroll_teacher(users["teacher"]).accept!
c_ur.enroll_student(users["student"]).accept!

grp = c_pub.groups.create!(name: "Study Group")
grp.add_user(users["student"])

root_f = Folder.root_folders(c_pub).first
sub_vis = root_f.sub_folders.create!(name: "Lectures", context: c_pub)
sub_hid = root_f.sub_folders.create!(name: "Drafts", context: c_pub, workflow_state: "hidden")
sub_lock = root_f.sub_folders.create!(name: "Locked", context: c_pub, locked: true)
sub_nested = sub_vis.sub_folders.create!(name: "Week 1", context: c_pub)

ur_root_f = Folder.root_folders(c_ur).first
grp_root_f = Folder.root_folders(grp).first
user_root_f = Folder.root_folders(users["teacher"]).first

def create_att(context:, folder:, user:, filename:, content_type:, body:, **attrs)
  att = context.attachments.build(
    folder:,
    user:,
    filename:,
    display_name: attrs.delete(:display_name) || filename,
    content_type:,
    size: body.bytesize,
    file_state: attrs.delete(:file_state) || "available",
    workflow_state: "processed",
    **attrs
  )
  att.uploaded_data = ActionDispatch::Http::UploadedFile.new(
    tempfile: Tempfile.new(["upload", File.extname(filename)]).tap { |f| f.binmode; f.write(body); f.rewind },
    filename:,
    type: content_type
  )
  att.save!
  att
end

a_vis = create_att(context: c_pub, folder: root_f, user: users["teacher"], filename: "syllabus.pdf", content_type: "application/pdf", body: "%PDF-1.4\nhello\n")
a_hid = create_att(context: c_pub, folder: root_f, user: users["teacher"], filename: "answers.txt", content_type: "text/plain", body: "secret", file_state: "hidden")
a_lock = create_att(context: c_pub, folder: sub_vis, user: users["teacher"], filename: "exam.txt", content_type: "text/plain", body: "exam body", locked: true)
a_img = create_att(context: c_pub, folder: sub_vis, user: users["teacher"], filename: "diagram.png", content_type: "image/png", body: "\x89PNG\r\n\x1a\nfake".b)
a_dup1 = create_att(context: c_pub, folder: sub_nested, user: users["teacher"], filename: "dup.txt", content_type: "text/plain", body: "same content")
a_dup2 = create_att(context: c_pub, folder: sub_vis, user: users["teacher"], filename: "dup.txt", content_type: "text/plain", body: "same content")
a_ur = create_att(context: c_ur, folder: ur_root_f, user: users["teacher"], filename: "reading.pdf", content_type: "application/pdf", body: "%PDF-1.4\nbook\n")
ur = UsageRights.create!(context: c_ur, use_justification: "own_copyright", license: "cc_by", legal_copyright: "2026 Prof")
a_ur.update!(usage_rights: ur)
a_grp = create_att(context: grp, folder: grp_root_f, user: users["student"], filename: "notes.txt", content_type: "text/plain", body: "group notes")
a_user = create_att(context: users["teacher"], folder: user_root_f, user: users["teacher"], filename: "personal.txt", content_type: "text/plain", body: "my file")

out.merge!(
  root_account: root.id,
  c_pub: c_pub.id,
  c_ur: c_ur.id,
  grp: grp.id,
  root_f: root_f.id,
  sub_vis: sub_vis.id,
  sub_hid: sub_hid.id,
  sub_lock: sub_lock.id,
  sub_nested: sub_nested.id,
  ur_root_f: ur_root_f.id,
  grp_root_f: grp_root_f.id,
  user_root_f: user_root_f.id,
  a_vis: a_vis.id,
  a_vis_uuid: a_vis.uuid,
  a_hid: a_hid.id,
  a_lock: a_lock.id,
  a_img: a_img.id,
  a_dup1: a_dup1.id,
  a_dup2: a_dup2.id,
  a_ur: a_ur.id,
  a_grp: a_grp.id,
  a_user: a_user.id
)
puts JSON.generate(out)
