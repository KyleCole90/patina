# Exercise publication errors and both invitation paths on a private slot.
raise unless Rails.env.test? && !Canvas::Plugin.find!("grade_export").enabled?
Account.site_admin
account = Account.default
course = Course.create!(account:, name: "Delivery", workflow_state: "available")
teacher = User.create!(name: "Sender")
course.enroll_teacher(teacher, enrollment_state: "active")
student = course.enroll_student(User.create!(name: "Active"), enrollment_state: "active")
course.enroll_student(User.create!(name: "Pending"), enrollment_state: "creation_pending")
course.enroll_student(User.create!(name: "Invited"), enrollment_state: "invited")
account.enable_feature!(:horizon_course_setting)
horizon = Course.create!(account:, name: "Ingestion")
horizon.update_columns(horizon_course: true)
previous = Delayed::Job.ids
course.delay.invite_uninvited_students
course.delay.re_send_invitations!(teacher)
course.delay.send_final_grades_to_endpoint(teacher, student.user_id)
course.delay.clear_todo_list_cache(:admins)
course.delay.touch_admins
course.delay.ingest_horizon_content
horizon.delay.ingest_horizon_content
jobs = Delayed::Job.where.not(id: previous).order(:id).to_a
raise jobs.map(&:tag).inspect unless jobs.size == 7
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
puts "COURSE #{course.id}"
Timecop.freeze(Time.utc(2026, 4, 2)) do
  Course.transaction do
    Delayed::Job.transaction do
      jobs.each do |job|
        begin
          job.invoke_job
        rescue NoMethodError => e
          raise unless job.tag == "Course#ingest_horizon_content" && e.name == :allowed_attachment_content_types
          puts "PINE #{job.id} #{e.message}"
        rescue RuntimeError => e
          raise unless job.tag == "Course#send_final_grades_to_endpoint" && e.message == "final grade publishing disabled"
          puts "FAILURE #{e.message}"
        end
      end
      %w[enrollments enrollment_states scores messages].each do |table|
        column = table == "enrollments" ? "id" : "enrollment_id"
        rows = if table == "messages"
                 Course.connection.select_values("SELECT to_jsonb(t)::text FROM public.messages t ORDER BY id")
               else
                 Course.connection.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{column} IN (SELECT id FROM public.enrollments WHERE course_id = #{course.id}) ORDER BY #{column}, 1")
               end
        puts "EXPECT #{table} #{rows.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
