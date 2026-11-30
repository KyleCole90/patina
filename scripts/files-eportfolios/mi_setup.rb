# frozen_string_literal: true
# Fixture for files#show ?module_item_id= (wave 14): two students (one per
# server) open a module's file; their asset accesses are compared after.
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "MI14 Course", account:)
course.offer!
a, a_p = mk("MI14 A")
b, b_p = mk("MI14 B")
t, t_p = mk("MI14 T")
course.enroll_student(a, enrollment_state: "active")
course.enroll_student(b, enrollment_state: "active")
course.enroll_teacher(t, enrollment_state: "active")
file = course.attachments.create!(uploaded_data: StringIO.new("plain"), filename: "mod notes.txt", content_type: "text/plain")
zip = course.attachments.create!(uploaded_data: StringIO.new("PK"), filename: "bundle.zip", content_type: "application/zip")
mod = course.context_modules.create!(name: "M")
tag = mod.add_item(type: "attachment", id: file.id)
ztag = mod.add_item(type: "attachment", id: zip.id)
mod.completion_requirements = { tag.id => { type: "must_view" } }
mod.save!
path = "/courses/#{course.id}/files/#{file.id}?module_item_id=#{tag.id}&fd_cookie_set=1"
zpath = "/courses/#{course.id}/files/#{zip.id}?module_item_id=#{ztag.id}"
puts({ a_p: a_p.id, b_p: b_p.id, t_p: t_p.id, a: a.id, b: b.id, t: t.id, course: course.id, file: file.id, path:, zpath:, mod: mod.id }.to_json)
