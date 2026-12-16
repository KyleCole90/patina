raise unless Rails.env.test?
raise if Qti.migration_executable || Canvas::Plugin.find(:qti_converter).settings[:enabled]
user = User.create!(name: "QTI teacher")
course = Course.create!(account: Account.default, name: "QTI",workflow_state:"available")
cm = course.content_migrations.create!(user:,migration_type:"qti_converter",workflow_state:"converting",migration_settings:{import_immediately:true})
cm.reset_job_progress
job=Canvas::Migration::Worker::QtiWorker.enqueue(cm)
puts "INPUT #{[job.id,job.tag,job.handler].to_json}"
puts "COURSE #{course.id}"
puts "MIGRATION #{cm.id}"
Timecop.freeze(Time.utc(2026,4,2)) do
  Course.transaction do
    Delayed::Job.transaction do
      Delayed::Worker.running_job(job) { job.invoke_job }
      {content_migrations:"id=#{cm.id}",progresses:"context_id=#{cm.id} AND context_type='ContentMigration'",folders: "context_type='Course' AND context_id=#{course.id}",
       attachments: "context_type='Course' AND context_id=#{course.id}", migration_issues:"content_migration_id=#{cm.id}",delayed_jobs:"id>#{job.id}"}.each do |table,condition|
        conn=table == :delayed_jobs ? Delayed::Job.connection : Course.connection
        puts "EXPECT #{table} #{conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{condition} ORDER BY id").to_json}"
      end
      report = cm.migration_issues.first.error_report_id
      puts "REPORT #{Course.connection.select_value("SELECT (to_jsonb(t)-'id'-'data'-'backtrace')::text FROM public.error_reports t WHERE id=#{report}")}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
