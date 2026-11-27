# frozen_string_literal: true
# Fixture for rce_linked_file_instfs_ids parity (wave 12).
require "json"

account = Account.default
course = Course.create!(name: "RCE Linked", account:)
course.offer!
other = Course.create!(name: "RCE Other", account:)

def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("RL Teacher")
student, student_p = mk("RL Student")
admin, admin_p = mk("RL Admin")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
account.account_users.create!(user: admin)

def att(ctx, name, uuid, **opts)
  Attachment.create!(context: ctx, filename: name, display_name: name, uploaded_data: StringIO.new("x"), instfs_uuid: uuid, **opts)
end
doc = att(course, "test.docx", "doc")
image = att(course, "img.jpg", "image")
media = att(course, "a.mp3", "media", media_entry_id: "m_entry")
hidden = att(course, "h.jpg", "hid", file_state: "hidden")
diff = att(other, "b.mp3", "media2", media_entry_id: "m2")
user_doc = att(teacher, "u.jpg", "udoc")
gone = att(course, "gone.jpg", "gone")
new_doc = att(course, "new.jpg", "new_doc")
old_doc = att(course, "old.jpg", "old_doc")
Attachment.where(id: gone).update_all(file_state: "deleted")
Attachment.where(id: old_doc).update_all(file_state: "deleted", replacement_attachment_id: new_doc.id)

puts({ course: course.id, other: other.id, teacher: teacher.id, teacher_uuid: teacher.uuid, student_uuid: student.uuid,
       teacher_p: teacher_p.id, student_p: student_p.id, admin_p: admin_p.id,
       doc: doc.id, image: image.id, media: media.id, hidden: hidden.id, diff: diff.id, user_doc: user_doc.id,
       gone: gone.id, old_doc: old_doc.id }.to_json)
