# frozen_string_literal: true
# Fixture for logged-out course files pages (wave 13).
require "json"
def course(name, **attrs)
  c = Course.create!(name:, course_code: name.upcase.tr(" ", "_"), account: Account.default, **attrs)
  c.offer!
  c
end
pub = course("AF Public", is_public: true)
priv = course("AF Private")
[pub, priv].each do |c|
  Attachment.create!(context: c, filename: "a.pdf", display_name: "a.pdf", content_type: "application/pdf", uploaded_data: StringIO.new("%PDF"), folder: Folder.root_folders(c).first)
end
u = User.create!(name: "AF Student")
up = u.pseudonyms.create!(unique_id: "af_#{SecureRandom.hex(4)}@example.com", account: Account.default)
pub.enroll_student(u, enrollment_state: "active")
pages = [
  ["public anon", "/courses/#{pub.id}/files", nil, 200],
  ["public anon folder", "/courses/#{pub.id}/files/folder/course%20files", nil, 200],
  ["public anon search", "/courses/#{pub.id}/files/search?search_term=a", nil, 200],
  ["public student", "/courses/#{pub.id}/files", "student", 200],
  ["private anon", "/courses/#{priv.id}/files", nil, 302],
]
puts({ student_p: up.id, pages: }.to_json)
