require "/gate/case_helper"
# SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix against the loopback
# Turnitin fake (198.18.249.12): re-download a submission's original file into
# its legacy attachment (no root_account_id), then mail the fixer result.
gate_case do
  course = Course.find(W[:course]); s1 = User.find(W[:s1])
  tool = course.context_external_tools.create!(name: "Turnitin", consumer_key: "tii-key", shared_secret: "tii-secret",
                                               url: "http://198.18.249.12/launch", privacy_level: "public")
  assignment = course.assignments.create!(title: "Plagiarism check", submission_types: "external_tool", points_possible: 10,
                                          workflow_state: "published",
                                          external_tool_tag_attributes: { url: tool.url, content: tool })
  att = Attachment.new(context: assignment, user: s1, filename: "old.txt", display_name: "old.txt",
                       content_type: "text/plain", workflow_state: "processed", file_state: "available")
  io = StringIO.new("broken copy")
  io.define_singleton_method(:original_filename) { "old.txt" }
  io.define_singleton_method(:content_type) { "text/plain" }
  att.uploaded_data = io
  att.save!
  Attachment.where(id: att).update_all(root_account_id: nil)
  sub = assignment.submissions.find_by!(user: s1)
  placement = ENV.fetch("TII_PLACEMENT", "/placement")
  sub.update_columns(submission_type: "online_upload", submitted_at: 1.day.ago, attachment_ids: att.id.to_s,
                     turnitin_data: { "attachment_#{att.id}" => { status: "error",
                                                                 outcome_response: { "outcomes_tool_placement_url" => "http://198.18.249.12#{placement}" } } })
  Delayed::Job.delete_all
  fixer = SupportHelpers::Tii::LtiAttachmentFixer.new("support@example.com", 3.days.ago, sub.id, att.id)
  fixer.delay.monitor_and_fix
end
