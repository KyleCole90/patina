raise unless Rails.env.test?
account=Account.default
course=Course.create!(account:,name:"Report & Pace",workflow_state:"available",enable_course_paces:true,start_at: Time.utc(2026,3,30),restrict_enrollments_to_course_dates:true)
section=course.default_section
user=User.create!(name:"Report Teacher")
student=User.create!(name:"Report Student")
enrollment=course.enroll_student(student,enrollment_state:"active")
pace=course.course_paces.create!(workflow_state:"active",selected_days_to_skip:["sat","sun"],exclude_weekends:true)
mod=course.context_modules.create!(name:"First module")
assignment=course.assignments.create!(name:"One & Two",points_possible:5,workflow_state:"published",submission_types:"online_upload")
tag=mod.add_item(id:assignment.id,type:"assignment")
item=pace.course_pace_module_items.find_or_initialize_by(module_item:tag)
item.update!(duration:3)
report=course.course_reports.create!(user:,course:,report_type:"course_pace_docx",root_account: account,parameters:{section_ids:[section.id.to_s],enrollment_ids: ENV["BOTH"] ? [enrollment.id.to_s] : []}.with_indifferent_access)
progress=Progress.create!(context:report,tag:"course_report",completion:0)
progress.process_job(report,:run_report,{priority:Delayed::LOW_PRIORITY,strand:"course_report:#{course.id}"})
job=Delayed::Job.find(progress.reload.delayed_job_id)
puts "INPUT #{[job.id,job.tag,job.handler].to_json}"
puts "KEYS #{[report.id,progress.id].to_json}"
Timecop.freeze(Time.utc(2026,4,2)) do
  Course.transaction do
    Delayed::Job.transaction do
      Delayed::Worker.running_job(job) { job.invoke_job }
      report.reload
      puts "BYTES #{Base64.strict_encode64(report.attachment.open.read)}" if report.attachment
      {course_reports:"id=#{report.id}",progresses:"id=#{progress.id}",attachments:"context_type='CourseReport' AND context_id=#{report.id}",delayed_jobs:"id>#{job.id}"}.each do |table,condition|
        conn=table == :delayed_jobs ? Delayed::Job.connection : Course.connection
        puts "EXPECT #{table} #{conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{condition} ORDER BY id").to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
