# frozen_string_literal: true
# Two mirrored worlds for content_shares#create parity (wave 12).
require "json"
out = {}
%w[a b].each do |side|
  course = Course.create!(name: "CSC #{side}", course_code: "CSC")
  course.offer!
  mk = lambda do |n|
    u = User.create!(name: "CSC #{n}")
    p = u.pseudonyms.create!(unique_id: "csc_#{n.downcase}_#{side}_#{SecureRandom.hex(3)}@example.com", account: Account.default)
    course.enroll_teacher(u, enrollment_state: "active")
    [u, p]
  end
  sender, sender_p = mk.call("Sender")
  recv, = mk.call("Receiver")
  a = course.assignments.create!(title: "Shared assignment")
  page = course.wiki_pages.create!(title: "Shared page", body: "x")
  mod = course.context_modules.create!(name: "Shared module")
  out[side] = { sender_p: sender_p.id, sender: sender.id, recv: recv.id, course: course.id, assignment: a.id, page: page.id, module: mod.id }
end
puts out.to_json
