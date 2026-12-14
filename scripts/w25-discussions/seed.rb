# frozen_string_literal: true

require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

(Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES + [Quizzes::QuizSubmissionEvent]).each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end
[Quizzes::QuizSubmissionEventPartitioner, SimplyVersioned::Partitioner].each(&:process)

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: defined?(ROOT_TZ) ? ROOT_TZ : "UTC")
Account.site_admin.enable_feature!(:disallow_threaded_replies_manage)
root.enable_feature!(:allow_attachment_association_creation)
root.enable_feature!(:file_association_access)
root.enable_feature!(:youtube_overlay)
Account.clear_special_account_cache!(force: true)


def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

root.enable_feature!(:discussion_checkpoints)
root.enable_feature!(:a11y_checker_ga1)
Account.clear_special_account_cache!(force: true)

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")

ids = {}
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", course_code: "C1", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |u| course.enroll_student(u, enrollment_state: "active") }
  ids[:course] = course.id
  graded = lambda do |title, points: 10|
    a = course.assignments.create!(title:, points_possible: points, submission_types: "discussion_topic", workflow_state: "published")
    t = course.discussion_topics.create!(title:, message: "<p>g</p>", user: teacher, assignment: a, workflow_state: "active")
    [t, a]
  end
  # plain graded topic, in a module, with an outcome alignment tag
  t, a = graded.call("Graded Plain")
  mod = course.context_modules.create!(name: "M1")
  mod.add_item(type: "discussion_topic", id: t.id)
  outcome = course.created_learning_outcomes.create!(short_description: "O1")
  course.root_outcome_group.add_outcome(outcome)
  outcome.align(t, course)
  t.discussion_entries.create!(message: "<p>e</p>", user: s1)
  ids[:graded] = t.id
  # graded topic with a grading rubric
  t, a = graded.call("Graded Rubric", points: 5)
  rubric = course.rubrics.create!(title: "R1", user: teacher, data: [{ points: 5, description: "c1", id: "c1", ratings: [{ points: 5, description: "Full", id: "r1" }, { points: 0, description: "None", id: "r2" }] }])
  rubric.associate_with(a, course, purpose: "grading", use_for_grading: true)
  ids[:graded_rubric] = t.id
  # assignment shared with a quiz
  t, a = graded.call("Graded Quiz")
  ids[:graded_quiz] = t.id
  # graded topic whose student entries submitted
  t, a = graded.call("Graded Entries")
  e1 = t.discussion_entries.create!(message: "<p>one</p>", user: s1)
  t.discussion_entries.create!(message: "<p>two</p>", user: s1)
  ids[:ge_topic] = t.id
  ids[:ge_entry] = e1.id
  # checkpointed topic
  ct = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed", user: teacher)
  ct.update!(reply_to_entry_required_count: 2)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC, dates: [], points_possible: 5)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY, dates: [], points_possible: 5, replies_required: 2)
  ct.reload
  root_e = ct.discussion_entries.create!(message: "<p>top</p>", user: s1)
  other = ct.discussion_entries.create!(message: "<p>other</p>", user: s2)
  r1 = ct.discussion_entries.create!(message: "<p>r1</p>", user: s1, parent_entry: other)
  ct.discussion_entries.create!(message: "<p>r2</p>", user: s1, parent_entry: other)
  ids[:cp_topic] = ct.id
  ids[:cp_root] = root_e.id
  ids[:cp_reply] = r1.id
  course.enable_feature!(:enhanced_rubrics)
  # announcements whose bodies exercise the a11y checker
  {
    svg: '<p>x</p><svg><a href="/a">link</a><a href="/a">link</a></svg><svg><a style="color:#777;background-color:#888">low contrast</a></svg>',
    frameset: '<frameset><frame src=x></frameset><img src=a.png>',
    css: '<p style="color: #777 /* c */; background-color: #888">low contrast one</p><p style="color:#777;background:url(a;b) #888">two words</p>' \
         '<p style="font-size: 1_0px; color:#999; background-color:#aaa">three words</p><p style="color:#zzz;background-color:#fff">bad color</p>' \
         '<p style="color: #777 {x}; background-color: #888">braces here</p><h1>t</h1><!-- c --><h3>skipped</h3>',
    deep: ("<div>" * 1200) + "<p>deep</p>" + ("</div>" * 1200),
    deep500: ("<div>" * 500) + "<h2>a</h2><h4>deep</h4>" + ("</div>" * 500),
    deep800: ("<div>" * 800) + "<h2>a</h2><h4>deep</h4>" + ("</div>" * 800),
    deep1000: ("<div>" * 999) + "<h2>a</h2><h4>deep</h4>" + ("</div>" * 999),
  }.each do |k, html|
    a = course.announcements.create!(title: "A11y #{k}", message: "<p>a</p>", user: teacher)
    a.update_column(:message, html)
    ids[:"ann_#{k}"] = a.id
  end
  # an ungraded topic for _method
  ids[:plain] = course.discussion_topics.create!(title: "Plain", message: "<p>p</p>", user: teacher, workflow_state: "active").id
end
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 30)) do
  q = Course.find(ids[:course]).quizzes.create!(title: "Graded Quiz Q")
  a = DiscussionTopic.find(ids[:graded_quiz]).assignment
  # a quiz linked to the assignment carries its points and group, as a synced quiz does
  q.update_columns(assignment_id: a.id, points_possible: a.points_possible, assignment_group_id: a.assignment_group_id)
end

%i[graded graded_rubric graded_quiz].each { |k| ids[:"#{k}_asg"] = DiscussionTopic.find(ids[k]).assignment_id }
# the rubrics env needs the site admin flag: W25_RUBRICS=1 run.sh pages
Account.site_admin.enable_feature!(:enhanced_rubrics_assignments) if ENV["W25_RUBRICS"] == "1"

puts ids.merge(
  root: root.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id, outsider: outsider.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
).to_json
