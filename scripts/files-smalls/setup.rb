# frozen_string_literal: true
# Fixture data for files-smalls gate 1 on the current test DB.

require "json"

Account.site_admin.enable_feature!(:instui_for_import_page)
account = Account.default
course = Course.create!(name: "Import <Course>", account: account)
course.offer!
empty = Course.create!(name: "Import Empty", account: account)

def make_user(name)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end

teacher, teacher_p = make_user("Imp Teacher")
student, student_p = make_user("Imp Student")
admin, admin_p = make_user("Imp Admin")
_outsider, outsider_p = make_user("Imp Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
empty.enroll_teacher(teacher, enrollment_state: "active")
account.account_users.create!(user: admin)

root = Folder.root_folders(course).first
sub = root.sub_folders.create!(name: "B <sub>", context: course)
sub.sub_folders.create!(name: "deep", context: course)
root.sub_folders.create!(name: "A first", context: course)
dated = Course.create!(name: "Import Dated", account: account, start_at: Time.utc(2026, 1, 5, 14, 0), conclude_at: Time.utc(2027, 5, 9, 9, 30))
dated.enroll_teacher(teacher, enrollment_state: "active")
banked = Course.create!(name: "Import Banked", account: account)
banked.enroll_teacher(teacher, enrollment_state: "active")
banked.assessment_question_banks.create!(title: "Bank 1")

def att(course, folder, name, ct, extra = {})
  a = course.attachments.create!({ uploaded_data: StringIO.new("hello #{name}"), filename: name, display_name: name, content_type: ct, folder: folder }.merge(extra))
  a.update_columns(content_type: ct)
  a.id
end
txt = att(course, root, "notes.txt", "text/plain")
pdf = att(course, root, "doc.pdf", "application/pdf")
img = att(course, root, "pic.png", "image/png")
htm = att(course, root, "page.html", "text/html")
bin = att(course, root, "blob.bin", "application/octet-stream")
locked = att(course, root, "locked.txt", "text/plain", locked: true)

puts({ dated: dated.id, txt: txt, pdf: pdf, img: img, htm: htm, bin: bin, locked: locked, course: course.id, empty: empty.id, banked: banked.id, teacher_p: teacher_p.id, teacher: teacher.id, student_p: student_p.id, admin_p: admin_p.id, outsider_p: outsider_p.id }.to_json)
