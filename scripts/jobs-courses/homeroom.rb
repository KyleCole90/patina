raise unless Rails.env.test?
Account.site_admin
root = Account.default
account = root.sub_accounts.create!(name: "Elementary")
account.settings[:enable_as_k5_account] = true
account.save!
home = Course.create!(account:, name: "Home", workflow_state: "available", homeroom_course: true)
course = Course.create!(account:, name: "Math", workflow_state: "available")
course.default_section
course.update_columns(sync_enrollments_from_homeroom: true, homeroom_course_id: home.id)
raise unless course.reload.can_sync_with_homeroom?
student = User.create!(name: "New student")
teacher = User.create!(name: "Current teacher")
home.enroll_student(student, enrollment_state: "active")
home.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "inactive")
progress = Progress.create!(context: course, tag: "sync_homeroom_enrollments")
progress.process_job(course, :sync_homeroom_enrollments, {})
job = Delayed::Job.find(progress.reload.delayed_job_id)
puts "INPUT #{[job.id,job.tag,job.handler].to_json}"
puts "COURSE #{course.id}"
puts "USERS #{[student.id,teacher.id].to_json}"
puts "PROGRESS #{progress.id}"
Timecop.freeze(Time.utc(2026,4,2)) do
  Course.transaction do
    Delayed::Job.transaction do
      progress.start
      course.sync_homeroom_enrollments(progress)
      conditions = {
        enrollments: "course_id = #{course.id}",
        enrollment_states: "enrollment_id IN (SELECT id FROM public.enrollments WHERE course_id = #{course.id})",
        users: "id IN (#{student.id}, #{teacher.id})",
        user_account_associations: "user_id IN (#{student.id}, #{teacher.id})",
        favorites: "context_type = 'Course' AND context_id = #{course.id}",
        progresses: "id = #{progress.id}",
        scores: "enrollment_id IN (SELECT id FROM public.enrollments WHERE course_id = #{course.id})",
        messages: "true",
        delayed_jobs: "id > #{job.id}"
      }
      conditions.each do |table,condition|
        conn = table == :delayed_jobs ? Delayed::Job.connection : Course.connection
        rows = conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{condition} ORDER BY 1")
        puts "EXPECT #{table} #{rows.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
