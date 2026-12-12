# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz resources", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
root.enable_feature!(:ai_experiences)
root.enable_feature!(:ai_experiences_context_file_upload)
out[:files] = %w[first second third].map do |name|
  Tempfile.create([name, ".txt"]) do |file|
    file.write(name)
    file.flush
    Attachment.create!(context: course, filename: "#{name}.txt", display_name: "#{name}.txt",
                       content_type: "text/plain", uploaded_data: Rack::Test::UploadedFile.new(file.path, "text/plain")).id
  end
end
exp = AiExperience.create!(course:, account: root, root_account: root, title: "Practice",
                           learning_objective: "Learn", pedagogical_guidance: "Explain")
out[:files].first(2).each { |id| exp.ai_experience_context_files.create!(attachment_id: id) }
exp.update_columns(context_index_status: "in_progress", llm_conversation_context_id: SecureRandom.uuid)
out[:exp] = exp.id
if (url = ENV["TEST_SERVICE"])
  root.feature_flags.create!(feature: "ai_experiences_v2_auth", state: "on")
  root.settings[:llm_conversation_service] = { api_jwt_token: "test-api", refresh_jwt_token: "test-refresh" }
  root.save!
  exp.update_columns(workflow_state: "published", llm_conversation_context_id: "test-context")
  exp.ai_experience_context_files.order(:id).zip(%w[first second]).each do |file, doc|
    file.update_column(:llm_conversation_service_document_id, doc)
  end
  %w[active broken expired].each do |name|
    out[name] = exp.ai_conversations.create!(user: users[:s], course:, llm_conversation_id: name,
                                            workflow_state: name == "active" ? "active" : "completed").id
  end
  Setting.set("llm_conversation_base_url", url)
end
puts out.to_json
