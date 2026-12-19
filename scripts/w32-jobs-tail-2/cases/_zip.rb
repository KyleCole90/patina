require "/gate/case_helper"
# Canvas::Migration::Worker::ZipFileWorker: unzip an uploaded archive into a
# course folder (zip_import), or fail with no file (zip_missing: fail_with_error!,
# re-raise, then Worker::Base#on_permanent_failure).
gate_case do
  course = Course.find(W[:course]); teacher = User.find(W[:teacher])
  folder = Folder.root_folders(course).first
  cm = course.content_migrations.create!(user: teacher, migration_type: "zip_file_importer", workflow_state: "queued",
                                         migration_settings: { folder_id: folder.id, import_immediately: true })
  cm.reset_job_progress
  unless ENV["ZIP_MISSING"]
    path = "/tmp/w32-inputs.zip"
    File.delete(path) if File.exist?(path)
    Zip::OutputStream.open(path) do |zip|
      { "notes/lesson.txt" => "first lesson", "__MACOSX/foo" => "skip", "week.html" => "<b>test</b>" }.each do |name, data|
        zip.put_next_entry(name)
        zip.write(data)
      end
    end
    att = Attachment.new(context: cm, display_name: "inputs.zip", workflow_state: "unattached", file_state: "deleted")
    Attachments::Storage.store_for_attachment(att, Canvas::UploadedFile.new(path, "application/zip"))
    att.save!
    cm.update!(attachment: att)
  end
  Canvas::Migration::Worker::ZipFileWorker.enqueue(cm)
end
