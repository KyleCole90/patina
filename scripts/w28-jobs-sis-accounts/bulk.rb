raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 12, 1)) do
  account = Account.create!(name: "Bulk root")
  admin, student, outsider, removed = 4.times.map { |i| User.create!(name: "Bulk user #{i}", workflow_state: "registered") }
  account.account_users.create!(user: admin)
  [admin, student, removed].each { |user| Pseudonym.create!(account:, user:, unique_id: "bulk-#{user.id}@example.org") }
  last = Delayed::Job.maximum(:id) || 0
  target = Account::BulkUpdate.new(account, admin)
  users = [admin, student, outsider].map { |u| u.id.to_s } + ["999999999"]
  update = Progress.create!(context: account, user: admin, tag: :update_multiple_users)
  update.process_job(target, :update_users, {}, user_ids: users, user_params: { event: "suspend" }.with_indifferent_access)
  remove = Progress.create!(context: account, user: admin, tag: :remove_users_from_account)
  remove.process_job(target, :remove_users, {}, user_ids: [removed.id.to_s, "999999998"])
  jobs = Delayed::Job.where("id > ?", last).order(:id).to_a
  raise unless jobs.size == 2
  puts "JOBS=#{jobs.map { |j| [j.id, j.tag] }.to_json}"
  tokens = Pseudonym.where(user: [student, removed]).pluck(:id, :perishable_token).to_h
  puts "TOKENS=#{tokens.keys.to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      raise unless student.pseudonyms.first!.suspended? && Pseudonym.where(user: removed).first!.deleted?
      tokens.each do |id, before|
        token = Pseudonym.find(id).perishable_token
        raise unless token.size == 20 && token != before
      end
      tables = %w[auditor_pseudonym_records accounts users pseudonyms user_account_associations communication_channels account_users progresses delayed_jobs failed_jobs messages]
      result = tables.to_h do |table|
        connection = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
        fields = case table
                 when "auditor_pseudonym_records" then "to_jsonb(t) - 'id' - 'hostname' - 'pid' - 'uuid'"
                 when "pseudonyms" then "to_jsonb(t) - 'perishable_token'"
                 else "t"
                 end
        [table, connection.select_value("SELECT COALESCE(jsonb_agg(#{fields} ORDER BY id),'[]') FROM public.#{table} t")]
      end
      puts "RESULT=#{result.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
