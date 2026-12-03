# Gate 1 seed for lti-a's tool-not-found redirects: per side, a course with a
# teacher, a student and an outsider, a 1.1 tool with no course_navigation
# placement, and a 1.3 tool without a resource_selection placement.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "nf_#{key}_#{side}_#{tag}@example.com", account: Account.default, password: "asdfasdf1", password_confirmation: "asdfasdf1")
    u
  end
  teacher = mk.call("Nf Teacher", "t")
  student = mk.call("Nf Student", "s")
  outsider = mk.call("Nf Outsider", "o")
  course = Account.default.courses.create!(name: "NF #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  t11 = course.context_external_tools.create!(name: "nf 1.1", consumer_key: "k", shared_secret: "s", url: "https://nf.example.com/launch")
  key = DeveloperKey.new(account: Account.default)
  key.generate_rsa_keypair!
  key.save!
  key.developer_key_account_bindings.first.update!(workflow_state: "on")
  t13 = course.context_external_tools.create!(name: "nf 1.3", consumer_key: "k", shared_secret: "s", url: "https://nf.example.com/l13",
                                              lti_version: "1.3", developer_key: key)
  out[side] = { tag:, course: course.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, o: outsider.pseudonyms.first.id,
                t11: t11.id, t13: t13.id }
end
puts JSON.generate(out)
