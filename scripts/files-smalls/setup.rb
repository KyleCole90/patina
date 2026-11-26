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
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
empty.enroll_teacher(teacher, enrollment_state: "active")
account.account_users.create!(user: admin)

root = Folder.root_folders(course).first
sub = root.sub_folders.create!(name: "B <sub>", context: course)
sub.sub_folders.create!(name: "deep", context: course)
root.sub_folders.create!(name: "A first", context: course)
banked = Course.create!(name: "Import Banked", account: account)
banked.enroll_teacher(teacher, enrollment_state: "active")
banked.assessment_question_banks.create!(title: "Bank 1")

puts({ course: course.id, empty: empty.id, banked: banked.id, teacher_p: teacher_p.id, teacher: teacher.id, student_p: student_p.id, admin_p: admin_p.id }.to_json)
