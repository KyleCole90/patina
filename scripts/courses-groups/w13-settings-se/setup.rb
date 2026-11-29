# frozen_string_literal: true
# Gate 1 fixtures for courses#settings with self-enrollment on.
require "json"
root = Account.default
root.settings[:self_enrollment] = ARGV[0] || "manually_created"
root.save!
root.canvas_authentication_provider.update_attribute(:self_registration, false)
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("SE Teacher")
course = lambda do |name, on|
  c = Course.create!(name:, account: root)
  c.offer!
  c.enroll_teacher(t, enrollment_state: "active")
  c.update!(self_enrollment: true) if on
  c
end
on = course.("SE On", true)
off = course.("SE Off", false)
bp = course.("SE Blueprint", true)
MasterCourses::MasterTemplate.set_as_master_course(bp)
sis = course.("SE SIS", true)
sis.update_column(:sis_source_id, "SIS#{rand(10**8)}")
puts JSON.generate(teacher: t.pseudonyms.first.id, on: on.id, off: off.id, bp: bp.id, sis: sis.id)
