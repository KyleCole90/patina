require "/gate/case_helper"

gate_case do
  course = Course.find(W[:course])
  user = User.find(W[:s1])
  file = course.attachments.create!(user:, folder: Folder.assert_path("uploads", course),
                                    filename: "legacy.txt", content_type: "text/plain",
                                    file_state: "deleted", workflow_state: "unattached")
  file.update_column(:root_account_id, nil)
  progress = Progress.new(context: user, user:, tag: :upload_via_url)
  progress.reset!
  Delayed::Job.delete_all
  executor = Services::SubmitHomeworkService.create_clone_url_executor("/relative", "rename", true, progress:)
  Services::SubmitHomeworkService.submit_job(file, progress, nil, nil, executor, false)
end
