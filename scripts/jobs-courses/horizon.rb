raise unless Rails.env.test?
account = Account.default
account.enable_feature!(:horizon_course_setting)
course = Course.create!(account:, name: "Career", workflow_state: "available")
teacher = User.create!(name: "Career Teacher")
assignment = course.assignments.create!(title: "Career Assignment", workflow_state: "published", submission_types: "on_paper", peer_reviews: true, peer_review_count: 2)
group = course.groups.create!(name: "Career Group")
topic = course.discussion_topics.build(title: "Career Topic", message: "hello", user: teacher, is_section_specific: true)
visibility = topic.discussion_topic_section_visibilities.build(course_section: course.default_section)
topic.save!
errors = Courses::HorizonService.validate_course_contents(course)
progress = Progress.create!(context: course,user: teacher,tag: :convert_course_to_horizon)
progress.process_job(Courses::HorizonService, :convert_course_to_horizon, {run_at: Time.zone.now, priority: Delayed::HIGH_PRIORITY}, context: course, errors:)
job = Delayed::Job.find(progress.reload.delayed_job_id)
puts "INPUT #{[job.id,job.tag,job.handler].to_json}"
puts "KEYS #{[course.id,assignment.id,group.id,topic.id,progress.id].to_json}"
# The singleton jobs are deferred until commit. Preserve the fixture rows,
# commit the job, then restore those rows for Rust on this private slot.
rows = {courses: course.id, assignments: assignment.id, groups: group.id, discussion_topics: topic.id, discussion_topic_section_visibilities: visibility.id, progresses: progress.id}
conn = Course.connection
rows.each do |table, id|
  conn.execute("CREATE TEMP TABLE before_#{table} AS SELECT * FROM public.#{table} WHERE id=#{id}")
end
versions = Version.where(versionable_type: "Assignment", versionable_id: assignment.id)
original = versions.ids
Timecop.freeze(Time.utc(2026, 4, 2)) do
  Delayed::Worker.running_job(job) { job.invoke_job }
  rows.each do |table, id|
    puts "EXPECT #{table} #{conn.select_values("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE id=#{id}").to_json}"
  end
  puts "EXPECT versions #{conn.select_values("SELECT to_jsonb(t)::text FROM public.versions t WHERE versionable_type='Assignment' AND versionable_id=#{assignment.id} ORDER BY number").to_json}"
  refresh = Progress.find_by!(context: course, tag: "refresh_content_participation_counts", id: (progress.id + 1)..)
  puts "REFRESH #{conn.select_value("SELECT to_jsonb(t)::text FROM public.progresses t WHERE id=#{refresh.id}")}"
  children = Delayed::Job.where(singleton: ["refresh_content_participation_counts:#{course.global_id}", "horizon_content_discovery:#{course.global_id}"]).where("id > ?", job.id)
  raise unless children.count == 2
  puts "EXPECT delayed_jobs #{Delayed::Job.connection.select_values("SELECT to_jsonb(t)::text FROM public.delayed_jobs t WHERE id IN (#{children.ids.join(",")}) ORDER BY id").to_json}"
  children.delete_all
  refresh.delete
  versions.where.not(id: original).delete_all
  rows.each do |table, id|
    fields = conn.columns(table).reject { |c| c.name == "id" || c.virtual? }.map { |c| conn.quote_column_name(c.name) }
    conn.execute("UPDATE public.#{table} t SET (#{fields.join(",")})=(SELECT #{fields.join(",")} FROM before_#{table}) WHERE t.id=#{id}")
  end
end
