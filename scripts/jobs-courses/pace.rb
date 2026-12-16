# Exercise the job body separately from Progress::Work start/finish.
raise unless Rails.env.test?
Account.site_admin
course = Course.create!(account: Account.default, name: "Bulk", workflow_state: "available")
students = 2.times.map { |i| course.enroll_student(User.create!(name: "Pace #{i}"), enrollment_state: "active") }
params = { end_date: "2026-06-03", exclude_weekends: "0", hard_end_dates: true, selected_days_to_skip: %w[mon thu] }.with_indifferent_access
course.run_bulk_assign_enrollment_paces_delayed_job(students.map { |e| e.id.to_s }, params)
job = Delayed::Job.order(:id).last
raise job.tag unless job.tag == "Course#bulk_assign_enrollment_paces"
puts "INPUT #{[job.id, job.tag, job.handler].to_json}"
puts "COURSE #{course.id}"
Timecop.freeze(Time.utc(2026, 4, 2)) do
  Delayed::Job.transaction do
    course.bulk_assign_enrollment_paces(nil, students.map(&:id), params)
    course.course_paces.order(:id).each do |pace|
      progress = Progress.find_by!(context: pace, tag: "course_pace_publish")
      publish = Delayed::Job.find(progress.delayed_job_id)
      puts "PACE #{[pace.id,progress.id,publish.id].to_json}"
      [pace, progress, publish].each do |row|
        puts "ROW #{row.class.connection.select_value("SELECT to_jsonb(t)::text FROM public.#{row.class.table_name} t WHERE id = #{row.id}")}"
      end
      progress.delete
      pace.delete
    end
    raise ActiveRecord::Rollback
  end
end
