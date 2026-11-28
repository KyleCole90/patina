# frozen_string_literal: true
# Two mirrored worlds for conversation stream item parity (wave 12).
require "json"
out = {}
%w[a b].each do |side|
  course = Course.create!(name: "SI Course #{side}", course_code: "SI#{side}")
  course.offer!
  users = %w[Sender Recip1 Recip2].map do |n|
    u = User.create!(name: "SI #{n} #{side}")
    p = u.pseudonyms.create!(unique_id: "si_#{n.downcase}_#{side}_#{SecureRandom.hex(3)}@example.com", account: Account.default)
    course.enroll_student(u, enrollment_state: "active")
    [u, p]
  end
  out[side] = { course: course.id, sender_p: users[0][1].id, recips: users[1..].map { |u, _| u.id }, users: users.map { |u, _| u.id } }
end
puts out.to_json
