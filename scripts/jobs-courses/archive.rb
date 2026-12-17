raise unless Rails.env.test?
Account.site_admin
account = Account.default
user = User.create!(name: "ZIP teacher")
course = Course.create!(account:, name: "Archive", workflow_state: "available")
course.update!(storage_quota: 128) if ENV["OVER_QUOTA"]
folder = Folder.root_folders(course).first
cm = course.content_migrations.create!(user:, migration_type: "zip_file_importer", workflow_state: "queued",
                                       migration_settings: {folder_id: folder.id, import_immediately: true})
cm.reset_job_progress
Zip::OutputStream.open("/tmp/inputs.zip") do |archive|
  {"notes/lesson.txt"=>"first lesson", "__MACOSX/foo"=>"skip", "week.html"=>"<b>test</b>"}.each do |name,data|
    archive.put_next_entry(name)
    archive.write(data)
  end
end
if ENV["REMOTE_ZIP"]
  # Keep both URL validation and download local to this runner.
  url = "https://files.invalid/inputs.zip"
  response = Struct.new(:code, :content_type, :data) do
    def read_body(dest)
      dest << data
    end
  end.new("200", "application/zip", File.binread("/tmp/inputs.zip"))
  CanvasHttp.define_singleton_method(:validate_url) do |value, **|
    raise unless value == url
    [nil, URI.parse(value)]
  end
  CanvasHttp.define_singleton_method(:get) do |value, &block|
    raise unless value == url
    puts "GET #{value}"
    block.call(response)
  end
  cm.migration_settings[:file_url] = url
  cm.save!
else
  attachment = Attachment.new(context: cm, display_name: "inputs.zip", workflow_state: "unattached", file_state: "deleted")
  Attachments::Storage.store_for_attachment(attachment,Canvas::UploadedFile.new("/tmp/inputs.zip","application/zip"))
  attachment.save!
  cm.update!(attachment:)
end
job = Canvas::Migration::Worker::ZipFileWorker.enqueue(cm)
puts "INPUT #{[job.id,job.tag,job.handler].to_json}"
puts "COURSE #{course.id}"
puts "MIGRATION #{cm.id}"
puts "ATTACHMENT #{attachment.id}" if attachment
puts "INPUT_BYTES #{Base64.strict_encode64(File.binread("/tmp/inputs.zip"))}"
Timecop.freeze(Time.utc(2026,4,2)) do
  Course.transaction do
    Delayed::Job.transaction do
      begin
        Delayed::Worker.running_job(job) { job.invoke_job }
      rescue Attachment::OverQuotaError => e
        puts "FAIL #{e.message}"
      end
      if ENV["REMOTE_ZIP"]
        source = cm.reload.attachment
        puts "SOURCE #{Course.connection.select_value("SELECT to_jsonb(t)::text FROM public.attachments t WHERE id=#{source.id}")}"
        data = source.open.read
        raise unless data == File.binread("/tmp/inputs.zip")
        require "attachment_fu/backends/s3_backend"
        # Exercise AttachmentFu's object lookup against a memory-only bucket.
        bucket = Object.new
        bucket.define_singleton_method(:object) do |key|
          puts "S3_KEY #{key}"
          object = Object.new
          object.define_singleton_method(:get) { Struct.new(:body).new(StringIO.new(data)) }
          object
        end
        source.extend(AttachmentFu::Backends::S3Backend)
        source.define_singleton_method(:bucket) { bucket }
        source.define_singleton_method(:attachment_options) { {path_prefix: "attachments"} }
        raise unless source.current_data == data
      end
      course.attachments.order(:id).each { |a| puts "BYTES #{a.display_name} #{Base64.strict_encode64(a.open.read)}" }
      {content_migrations: "id=#{cm.id}", progresses: "context_id=#{cm.id} AND context_type='ContentMigration'",
       folders: "context_type='Course' AND context_id=#{course.id}",
       attachments: "context_type='Course' AND context_id=#{course.id}",
       migration_issues: "content_migration_id=#{cm.id}", delayed_jobs: "id>#{job.id}"}.each do |table,condition|
        conn = table == :delayed_jobs ? Delayed::Job.connection : Course.connection
        puts "EXPECT #{table} #{conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{condition} ORDER BY id").to_json}"
      end
      if (report = cm.migration_issues.first&.error_report_id)
        puts "REPORT #{Course.connection.select_value("SELECT (to_jsonb(t)-'id'-'data'-'backtrace')::text FROM public.error_reports t WHERE id=#{report}")}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
