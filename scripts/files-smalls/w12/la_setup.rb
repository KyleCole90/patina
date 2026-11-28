# frozen_string_literal: true
# Fixture for api_show forbid_api_calls_for_limited_access_students (wave 12). Run last; disables the flag after.
require "json"
root = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
student, student_p = mk("LA Student")
teacher, teacher_p = mk("LA Teacher")
sub = root.sub_accounts.create!(name: "LA Limited")
sub.settings[:enable_limited_access_for_students] = true
sub.save!
root.enable_feature!(:allow_limited_access_for_students)
c = Course.create!(name: "LA Course", account: sub)
c.offer!
c.enroll_student(student, enrollment_state: "active")
c.enroll_teacher(teacher, enrollment_state: "active")
att = Attachment.create!(context: c, filename: "a.txt", display_name: "a.txt", uploaded_data: StringIO.new("x"), folder: Folder.root_folders(c).first)
puts({ student_p: student_p.id, teacher_p: teacher_p.id, att: att.id, course: c.id }.to_json)
