# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Banks", account: root, workflow_state: "available")
other = Course.create!(name: "Other banks", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Bank #{role}", workflow_state: "registered")
  out[role] = user.id
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
end
course.enroll_teacher(users[:t], enrollment_state: "active")
course.enroll_student(users[:s], enrollment_state: "active")
root.account_users.create!(user: users[:o])
course.assessment_question_banks.create!(title: "Own").bookmark_for(users[:t])
other.assessment_question_banks.create!(title: "Other").bookmark_for(users[:t])
root.assessment_question_banks.create!(title: "Inherited")
puts out.to_json
