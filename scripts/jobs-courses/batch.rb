raise unless Rails.env.test?
Account.site_admin
account = Account.default
admin = User.create!(name: "Manager")
account.account_users.create!(user: admin)
outsider = User.create!(name: "Stranger")
courses = %w[claimed available available completed deleted].map do |state|
  c = Course.create!(account:, name: "Batch #{state}", workflow_state: "claimed")
  c.update_columns(workflow_state: state)
  c
end
course_ids = courses.map(&:id)
previous = Delayed::Job.ids
batches = [
  [admin, [course_ids[0], course_ids[3], -1], "offer"],
  [admin, [course_ids[1]], "conclude"],
  [admin, [course_ids[2]], "delete"],
  [admin, [course_ids[4]], "undelete"],
  [outsider, [course_ids[1]], "delete"]
]
progresses = batches.map { |user,ids,event| Course.batch_update(account, user, ids, { event: }.with_indifferent_access, :api) }
jobs = Delayed::Job.where.not(id:previous).order(:id).to_a
puts "INPUT #{jobs.map { |job| [job.id, job.tag, job.handler] }.to_json}"
puts "COURSES #{course_ids.to_json}"
puts "PROGRESSES #{progresses.map(&:id).to_json}"
Timecop.freeze(Time.utc(2026,12,16,18)) do
  Course.transaction do
    Delayed::Job.transaction do
      jobs.each(&:invoke_job)
      %w[courses progresses auditor_course_records enrollments].each do |table|
        condition = case table
                    when "courses" then "id IN (#{course_ids.join(',')})"
                    when "progresses" then "id IN (#{progresses.map(&:id).join(',')})"
                    else "course_id IN (#{course_ids.join(',')})"
                    end
        rows = Course.connection.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{condition} ORDER BY 1")
        puts "EXPECT #{table} #{rows.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
