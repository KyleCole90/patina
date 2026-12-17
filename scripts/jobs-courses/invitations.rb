# Capture the after-commit broadcast on a private test slot.
raise unless Rails.env.test?
ActionMailer::Base.delivery_method = :test
account = Account.default
course = Course.create!(account:, name: "Invitations", workflow_state: "available")
teacher = User.create!(name: "Sender")
course.enroll_teacher(teacher, enrollment_state: "active")
enrollments = %w[creation_pending invited active].map do |state|
  user = User.create!(name: "Student #{state}", workflow_state: "registered")
  enrollment = course.enroll_student(user, enrollment_state: state)
  user.communication_channels.create!(path: "student-#{user.id}@example.invalid", path_type: "email", workflow_state: "active")
  enrollment
end
Notification.find_or_create_by!(name: "Enrollment Invitation")
channels = CommunicationChannel.where(user_id: enrollments.map(&:user_id)).ids
previous = Delayed::Job.maximum(:id)
course.delay.invite_uninvited_students
course.delay.re_send_invitations!(teacher)
jobs = Delayed::Job.where("id > ?", previous).order(:id).to_a
raise unless jobs.size == 2
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
puts "CHANNELS #{channels.to_json}"
conn = Course.connection
ids = enrollments.map(&:id).join(",")
tables = {enrollments: "id", enrollment_states: "enrollment_id", scores: "enrollment_id"}
tables.each do |table, column|
  conn.execute("CREATE TEMP TABLE before_#{table} AS SELECT * FROM public.#{table} WHERE #{column} IN (#{ids})")
end
Timecop.freeze(Time.utc(2026, 4, 2)) do
  jobs.each do |job|
    Delayed::Worker.running_job(job) { job.invoke_job }
    %w[messages delayed_messages].each do |table|
      rows = conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE communication_channel_id IN (#{channels.join(",")}) ORDER BY communication_channel_id, id")
      puts "AFTER #{job.id} #{table} #{rows.to_json}"
    end
  end
end
[Message, DelayedMessage].each { |model| model.where(communication_channel_id: channels).delete_all }
tables.each do |table, column|
  pk = table == :enrollment_states ? "enrollment_id" : "id"
  fields = conn.columns(table).reject { |c| c.name == pk || c.virtual? }.map { |c| conn.quote_column_name(c.name) }
  conn.execute("DELETE FROM public.#{table} WHERE #{column} IN (#{ids}) AND #{pk} NOT IN (SELECT #{pk} FROM before_#{table})")
  conn.execute("UPDATE public.#{table} t SET (#{fields.join(",")})=(SELECT #{fields.join(",")} FROM before_#{table} b WHERE b.#{pk}=t.#{pk}) WHERE #{column} IN (#{ids})")
end
