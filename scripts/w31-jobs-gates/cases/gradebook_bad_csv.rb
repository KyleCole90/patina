require "/gate/case_helper"
# Delayed::RetriableError: a malformed CSV fails the import without an
# error-level report for the job; Progress::Work still reports the failure.
gate_case do
  course = Course.find(W[:course]); teacher = User.find(W[:teacher])
  csv = "Student,ID,SIS Login ID,Section,Essay\n\"Sam Student\",#{W[:s1]},,Gates 101,8\n\"Sue \"Student\",#{W[:s2]},,Section B,9\n"
  io = StringIO.new(csv)
  io.define_singleton_method(:original_filename) { "grades.csv" }
  io.define_singleton_method(:content_type) { "text/csv" }
  att = Attachment.create!(context: course, uploaded_data: io)
  progress = Progress.create!(context: course, tag: "gradebook_upload") { |p| p.user = teacher }
  upload = GradebookUpload.create!(course:, user: teacher, progress:)
  att.update_columns(context_type: "GradebookUpload", context_id: upload.id)
  progress.process_job(GradebookImporter, :create_from, {}, upload, teacher, att.reload)
end
