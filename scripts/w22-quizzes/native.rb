# frozen_string_literal: true

root = Account.default
account = root.sub_accounts.create!(name: "Item banks")
course = Course.create!(name: "Native quiz", account:, workflow_state: "available")
out = { root: root.id, course: course.id, account: account.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
account.account_users.create!(user: users[:t])
account.enable_feature!(:new_quizzes_native_experience)
course.enable_feature!(:new_quizzes_native_experience)
course.enable_feature!(:smart_search)
tool = course.context_external_tools.create!(
  name: "New Quizzes", url: "https://example.com/launch", consumer_key: "key",
  shared_secret: "quiz-secret", tool_id: "Quizzes 2", workflow_state: "public",
  course_navigation: { enabled: true, custom_fields: { item_banks: "course" } }
)
account.context_external_tools.create!(
  name: "Account Quizzes", url: "https://example.com/launch", consumer_key: "key",
  shared_secret: "quiz-secret", tool_id: "Quizzes 2", workflow_state: "public",
  account_navigation: { enabled: true, custom_fields: { item_banks: "account" } }
)
assignment = course.assignments.create!(title: "Native", submission_types: "external_tool", workflow_state: "published")
assignment.external_tool_tag = ContentTag.create!(context: assignment, content: tool, url: tool.url, content_type: "ContextExternalTool")
assignment.save!
out[:assignment] = assignment.id
out[:ordinary] = course.assignments.create!(title: "Ordinary", workflow_state: "published").id
puts out.to_json
