# Run on a private, disposable test slot. Roll back the Rails job effects
# so Rust can execute against the very same rows and queue entries.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 6, 1)) do
  account, other, disabled = 3.times.map { |i| Account.create!(name: "Sync account #{i}") }
  user, peer = 2.times.map { |i| User.create!(name: "Sync user #{i}", workflow_state: "registered") }
  [account, other].each do |root|
    root.settings[:microsoft_sync_enabled] = true
    root.settings[:microsoft_sync_login_attribute] = "email"
    root.update_column(:settings, root[:settings])
  end
  [account, disabled].each do |root|
    UserAccountAssociation.create!(depth: 0, user:, account: root)
  end
  [account, other, disabled].product([user, peer]).each do |root, u|
    MicrosoftSync::UserMapping.create!(root_account: root, user: u, needs_updating: false)
  end
  CommunicationChannel.create!(user:, path: "sync@example.org", path_type: "email")
  FeatureFlag.insert!({ context_id: user.id, context_type: "User", feature: "sync_fixture", state: "on" })
  reports = [account, other].map do |root|
    report = AccountReport.create!(user:, account: root, report_type: "provisioning_csv")
    runner = report.account_report_runners.create!
    AccountReportRow.insert_all!([{ account_report_id: report.id, account_report_runner_id: runner.id, created_at: Time.now.utc }])
    report
  end
  UserAccountAssociation.create!(depth: 0, user: peer, account: other)
  user.update!(preferences: { dashboard_view: "activity", retained: true })
  Pseudonym.create!(account:, user:, unique_id: "sync-#{user.id}@example.org")
  key = DeveloperKey.insert!({ root_account_id: account.id, workflow_state: "active", sns_arn: "fixture" }).rows.first.first
  AccessToken.insert!({ user_id: user.id, root_account_id: account.id, developer_key_id: key, workflow_state: "active" })
  courses = 2.times.map { |i| Course.create!(account:, name: "Sync course #{i}", workflow_state: "available") }
  enrollments = courses.map { |course| course.enroll_user(user, "StudentEnrollment", enrollment_state: "active") }
  Favorite.create!(user:, context: courses.first)
  CourseAccountAssociation.where(course_id: courses.last, course_section_id: nil).update_all(depth: 4)
  courses.first.assignments.create!(title: "Merge recalculation", points_possible: 12, submission_types: "online_text_entry", workflow_state: "published", due_at: 2.days.from_now)
  submission = courses.first.assignments.first.submissions.first!
  submission.update_columns(cached_due_date: nil, updated_at: 1.day.ago)
  puts "SUBMISSION=#{submission.id}"
  [peer, user].each do |owner|
    folder = Folder.assert_path("docs", owner)
    %w[identical.txt collision.txt moved.txt].each do |name|
      next if owner == user && name == "moved.txt"
      checksum = name == "identical.txt" ? "same" : owner.id.to_s
      Attachment.create!(context: owner, user: owner, folder:, filename: name, display_name: name,
                         md5: checksum, file_state: "available", content_type: "text/plain", size: 3)
    end
  end
  standard = GradingStandard.create!(context: other, title: "Inherited", data: [["Pass", 0.6], ["Fail", 0.0]])
  other.update_column(:grading_standard_id, standard.id)
  child = other.sub_accounts.create!(name: "Inherited grading")
  term = other.enrollment_terms.create!(name: "Concluded term", end_at: 3.hours.ago)
  recently, by_term, older = [1.day.ago, nil, 2.days.ago].map do |end_time|
    course = Course.create!(account: child, enrollment_term: term, name: "Conclusion")
    course.update_columns(conclude_at: end_time, grading_standard_id: nil)
    course
  end
  CourseAccountAssociation.where(course_id: by_term, course_section_id: nil).update_all(depth: 4)
  categories = %w[Archive Keep].map { |name| InstitutionalTagCategory.create!(account:, name:) }
  tags = categories.flat_map do |category|
    [1, 2].map do |number|
      tag = category.institutional_tags.create!(name: "#{category.name} #{number}", description: "Tag")
      tag.institutional_tag_associations.create!(context: user)
      tag
    end
  end
  categories.first.update_column(:workflow_state, "deleted")
  tags[2].update_column(:workflow_state, "deleted")
  initial = Delayed::Job.maximum(:id) || 0
  reports.first.delay.delete_account_report_rows
  MicrosoftSync::UserMapping.delay.delete_user_mappings_for_account(other, 1)
  MicrosoftSync::UserMapping.delay.flag_as_needs_updating_if_using_email(user)
  user.delay.update_root_account_ids
  peer.delay.update_account_associations
  User.delay.update_account_associations([user.id, peer.id])
  account.update_user_dashboards
  AccessToken.delay.invalidate_mobile_tokens!(account, user:, skip_admins: false)
  account.delay.update_account_associations
  Enrollment.delay.batch_add_to_favorites([enrollments.last.id, -1])
  Enrollment.delay.recompute_due_dates_and_scores(user.id)
  Attachment.delay.migrate_attachments(peer, user)
  account.delay.provision_horizon_tenants(account, user)
  account.delay.delete_horizon_tenants(account, user)
  Account.delay.update_all_update_account_associations
  ConcludedGradingStandardSetter.delay.preserve_grading_standard_inheritance
  categories.first.delay(singleton: "InstitutionalTagCategory#cascade_archive_tags_#{categories.first.global_id}", priority: Delayed::LOW_PRIORITY).send(:cascade_archive_tags)
  tags[2].delay(singleton: "InstitutionalTag#cascade_archive_associations_#{tags[2].global_id}", priority: Delayed::LOW_PRIORITY).send(:cascade_archive_associations)
  jobs = Delayed::Job.where("id > ?", initial).order(:id).to_a
  raise jobs.map(&:tag).inspect unless jobs.size == 18
  puts "JOBS=#{jobs.map { |j| [j.id, j.tag] }.to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      started = ApplicationRecord.connection.select_value("SELECT now() AT TIME ZONE 'UTC'")
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      raise unless [recently, by_term, older].map { |c| c.reload.grading_standard_id } == [standard.id, standard.id, nil]
      raise unless tags.map { |tag| tag.institutional_tag_associations.active.count } == [0, 0, 0, 1]
      finished = ApplicationRecord.connection.select_value("SELECT clock_timestamp() AT TIME ZONE 'UTC'")
      raise "stale submission" unless submission.reload.updated_at.between?(started, finished)
      tables = %w[institutional_tag_categories institutional_tags institutional_tag_associations grading_standards enrollment_terms assignments submissions scores accounts courses course_account_associations enrollments favorites users pseudonyms access_tokens developer_keys user_account_associations communication_channels feature_flags account_reports account_report_runners account_report_rows microsoft_sync_user_mappings delayed_jobs failed_jobs messages attachments folders]
      result = tables.to_h do |table|
        connection = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
        # PostgreSQL sequence allocation survives rollback. Compare favorites by natural key.
        fields = table == "favorites" ? "to_jsonb(t) - 'id'" : "t"
        [table, connection.select_value("SELECT COALESCE(jsonb_agg(#{fields} ORDER BY id),'[]') FROM public.#{table} t")]
      end
      puts "RESULT=#{result.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
