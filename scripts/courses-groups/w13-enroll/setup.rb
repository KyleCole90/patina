# frozen_string_literal: true
# Gate 1 fixtures for GET /enroll/:code. ARGV[0]: open | terms | closed
require "json"
mode = ARGV[0] || "open"
root = Account.default
TermsOfService.ensure_terms_for_account(root)
root.terms_of_service.update!(passive: mode != "terms")
if mode != "closed"
  root.update_attribute(:settings, root.settings.merge(self_enrollment: "any", open_registration: true))
  root.canvas_authentication_provider.update_attribute(:self_registration, true)
else
  root.update_attribute(:settings, root.settings.merge(self_enrollment: "any", open_registration: false))
  root.canvas_authentication_provider.update_attribute(:self_registration, false)
end
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root, password: "asdfasdf", password_confirmation: "asdfasdf"); u.register!; u }
course = lambda do |name, active: true, &blk|
  c = Course.create!(name:, account: root)
  c.offer! if active
  blk&.call(c)
  c.self_enrollment = true
  c.save!
  c
end
out = {}
out[:pub] = course.("Self <b>Enroll</b> & Co")
out[:future] = course.("Future Course") { |c| c.start_at = 1.week.from_now; c.restrict_enrollments_to_course_dates = true }
out[:unpub] = course.("Unpub Course", active: false)
out[:full] = course.("Full Course") { |c| c.self_enrollment_limit = 0 }
out[:blueprint] = course.("Blueprint Course")
MasterCourses::MasterTemplate.set_as_master_course(out[:blueprint])
out[:closed] = course.("Closed Course") { |c| c.conclude_at = 1.day.ago; c.restrict_enrollments_to_course_dates = true }
outsider = mk.("Outsider")
member = mk.("Member")
out.each_value { |c| c.enroll_student(member, enrollment_state: "active") unless c.name =~ /Full|Blueprint|Closed/ }
codes = out.transform_values(&:self_enrollment_code)
puts JSON.generate(codes:, course_ids: out.transform_values(&:id), outsider: outsider.pseudonyms.first.id, member: member.pseudonyms.first.id)
