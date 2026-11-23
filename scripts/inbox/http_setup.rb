# frozen_string_literal: true
# Seeds slot DB with users, courses, sections, groups, enrollments, conversations,
# messages, deleted messages, batches, and catalog courses for the inbox HTTP parity gate.
# Outputs one JSON line to stdout.
require "json"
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

site_admin_acc = Account.site_admin
root = Account.default
root.settings = (root.settings || {}).merge(enable_course_catalog: true)
root.save!

def mk_user(root, name, sis_id: nil, pronouns: nil, admin: false, site_admin: nil)
  u = User.create!(name: name, short_name: name, sortable_name: name.split.reverse.join(", "))
  u.pronouns = pronouns if pronouns
  u.save!
  p = u.pseudonyms.create!(
    account: root,
    unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com",
    sis_user_id: sis_id
  )
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  root.account_users.create!(user: u) if admin
  site_admin.account_users.create!(user: u) if site_admin
  token = u.access_tokens.create!(purpose: "http_diff").full_token
  { id: u.id, token: token, pseudonym: p.id, user: u }
end

admin = mk_user(root, "Admin User", admin: true, site_admin: site_admin_acc)
teacher = mk_user(root, "Teacher Alpha")
student1 = mk_user(root, "Student Bravo", sis_id: "SIS-S1", pronouns: "They/Them")
student2 = mk_user(root, "Student Charlie", sis_id: "SIS-S2")
student3 = mk_user(root, "Student Delta")
observer = mk_user(root, "Observer Echo")
outsider = mk_user(root, "Outsider Foxtrot")

course1 = Course.create!(
  name: "Intro Computer Science",
  course_code: "CS101",
  account: root,
  root_account: root,
  workflow_state: "available",
  is_public: true,
  open_enrollment: true,
  public_description: "Welcome to CS101"
)
course2 = Course.create!(
  name: "Advanced Databases",
  course_code: "CS401",
  account: root,
  root_account: root,
  workflow_state: "available",
  is_public: false
)
course_public = Course.create!(
  name: "Public Design",
  course_code: "DES101",
  account: root,
  root_account: root,
  workflow_state: "available",
  is_public: true,
  is_public_to_auth_users: true,
  open_enrollment: false
)

sec1 = course1.course_sections.create!(name: "Section A")
sec2 = course1.course_sections.create!(name: "Section B")

course1.enroll_teacher(teacher[:user], enrollment_state: "active", section: sec1)
course1.enroll_student(student1[:user], enrollment_state: "active", section: sec1)
course1.enroll_student(student2[:user], enrollment_state: "active", section: sec2)
course1.enroll_user(observer[:user], "ObserverEnrollment", enrollment_state: "active", associated_user_id: student1[:id])
course2.enroll_teacher(teacher[:user], enrollment_state: "active")
course2.enroll_student(student3[:user], enrollment_state: "active")

group1 = course1.groups.create!(name: "Study Group One", context: course1, account: root)
group1.add_user(student1[:user])
group1.add_user(student2[:user])

# Seed private conversation between teacher and student1 in course1
c_priv = teacher[:user].initiate_conversation([student1[:user]], true, context: course1).conversation
m_priv1 = c_priv.add_message(teacher[:user], "Hello Bravo, welcome to CS101!", tags: [course1.asset_string])
m_priv2 = c_priv.add_message(student1[:user], "Thanks professor!", tags: [course1.asset_string])
cp_t = c_priv.conversation_participants.find_by!(user_id: teacher[:id])
cp_t.starred = true
cp_t.save!
c_priv.conversation_participants.find_by!(user_id: student1[:id]).update!(workflow_state: "unread")

# Seed group conversation between teacher, student1, student2 in course1
c_grp = teacher[:user].initiate_conversation([student1[:user], student2[:user]], false, subject: "Group Chat", context: course1).conversation
m_grp1 = c_grp.add_message(teacher[:user], "Group kickoff message")
m_grp2 = c_grp.add_message(student1[:user], "Sounds good!")
m_grp3 = c_grp.add_message(student2[:user], "Count me in!")
c_grp.conversation_participants.find_by!(user_id: student2[:id]).update!(workflow_state: "archived")

# Seed a conversation with soft-deleted messages (for /deleted and /restore)
c_del = teacher[:user].initiate_conversation([student1[:user]], false, subject: "Deleted Thread", context: course1).conversation
m_del = c_del.add_message(student1[:user], "Oops wrong message")
cp_del = c_del.conversation_participants.find_by!(user_id: student1[:id])
cp_del.remove_messages(:all)
cp_del.update!(message_count: 0, last_message_at: nil)

# Seed a conversation with an attachment and a media_comment
att_folder = teacher[:user].conversation_attachments_folder
att1 = teacher[:user].attachments.create!(
  folder: att_folder,
  user: teacher[:user],
  filename: "notes.txt",
  display_name: "notes.txt",
  content_type: "text/plain",
  size: 12,
  file_state: "available",
  workflow_state: "processed"
)
att2 = teacher[:user].attachments.create!(
  folder: att_folder,
  user: teacher[:user],
  filename: "extra.pdf",
  display_name: "extra.pdf",
  content_type: "application/pdf",
  size: 42,
  file_state: "available",
  workflow_state: "processed"
)
mo1 = MediaObject.create!(
  media_id: "m-123456",
  media_type: "audio",
  title: "Voice Memo",
  user: teacher[:user],
  context: teacher[:user],
  root_account_id: root.id
)
c_media = teacher[:user].initiate_conversation([student1[:user]], false, subject: "Media Thread", context: course1).conversation
m_media = c_media.add_message(
  teacher[:user],
  "Check out the attachment and audio",
  attachment_ids: [att1.id],
  media_comment_id: mo1.media_id,
  media_comment_type: "audio"
)

# Seed a conversation batch for teacher
m_batch = ConversationMessage.create!(author: teacher[:user], body: "Batch Body")
batch = ConversationBatch.new(
  user: teacher[:user],
  subject: "Batch Subject",
  root_conversation_message: m_batch,
  recipient_ids: [student1[:id], student2[:id]],
  context: course1,
  workflow_state: "sending"
)
batch.define_singleton_method(:queue_delivery) {}
batch.save!

def pub(u)
  { id: u[:id], token: u[:token], pseudonym: u[:pseudonym] }
end

puts JSON.generate({
  root_id: root.id,
  admin: pub(admin),
  teacher: pub(teacher),
  student1: pub(student1),
  student2: pub(student2),
  student3: pub(student3),
  observer: pub(observer),
  outsider: pub(outsider),
  course1: course1.id,
  course2: course2.id,
  course_public: course_public.id,
  sec1: sec1.id,
  sec2: sec2.id,
  group1: group1.id,
  conv_priv: c_priv.id,
  m_priv1: m_priv1.id,
  m_priv2: m_priv2.id,
  conv_grp: c_grp.id,
  m_grp1: m_grp1.id,
  m_grp2: m_grp2.id,
  m_grp3: m_grp3.id,
  conv_del: c_del.id,
  m_del: m_del.id,
  conv_media: c_media.id,
  m_media: m_media.id,
  att1_id: att1.id,
  att2_id: att2.id,
  batch_id: batch.id,
})
