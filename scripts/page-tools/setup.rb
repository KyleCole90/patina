# Gate 1 fixture for page-tools, in three runs: MODE=base wipes the DB and
# (with TOOLS=1) installs the root account's tools: LTI 1.1 and 1.3, every
# placement, labels, visibility, required permissions, root_account_only,
# disabled and deleted tools, Quizzes 2 and Item Banks, and an LTI 2 tool proxy
# with a course_navigation handler. MODE=side SIDE=rails|rust then builds one
# side's identical copy: a sub-account, courses in each, a course outside the
# pages' chains, users, a group, and (TOOLS=1) tools on the sub-account, a
# course, the other course and the group. Each side's requests hit its own copy.
# PT_TZ=1 puts the root, the sub-account, courses and users in different
# time zones and dates the content, so pages show times in Time.zone and
# in the course's zone.
require "json"
Dir["/usr/src/app/spec/factories/*.rb"].each { |f| require f rescue nil }
include Factories
tools = ENV["TOOLS"] == "1"
tz = ENV["PT_TZ"] == "1"
a = Account.default
t11 = lambda do |ctx, name, settings, **over|
  ctx.context_external_tools.create!({ name:, consumer_key: "key", shared_secret: "secret",
                                       url: "http://#{name.parameterize}.example.com/launch", settings: }.merge(over))
end

if ENV["MODE"] == "base"
  conn = ActiveRecord::Base.connection
  dirty = conn.non_empty_tables
  if dirty.any?
    conn.transaction do
      conn.execute("SET LOCAL session_replication_role = replica")
      dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
    end
  end
  # long ids, distinct across tables, so the gate can rename them without
  # touching other numbers (under 5M: versions is partitioned by id), and
  # new on each run, so the servers' caches never see a reused id
  salt = rand(4_000)
  conn.select_values("SELECT sequencename FROM pg_sequences WHERE schemaname = 'public' AND sequencename NOT LIKE '%shards%' ORDER BY 1").each_with_index do |q, k|
    conn.execute("ALTER SEQUENCE #{conn.quote_table_name(q)} RESTART WITH #{1_000_000 + (k * 5_000) + salt}")
  end
  Account.ensure_dummy_root_account
  Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
  a = Account.default
  a.manually_created_courses_account # Rails' dashboard makes it lazily, once
  a.update!(default_time_zone: tz ? "America/Chicago" : nil)
  # horizon courses need the account's setting (both sides' horizon course)
  a.enable_feature!(:horizon_course_setting)
  # made lazily by the first outcomes or rubrics page: make it now, so
  # neither side's pages create it for the other
  a.root_outcome_group
  LearningOutcomeGroup.global_root_outcome_group
  if tools
    dk = DeveloperKey.create!(account: a, name: "pt key", redirect_uris: ["http://x.example.com"])
    t13 = lambda do |ctx, name, settings|
      t11.call(ctx, name, settings, use_1_3: true, developer_key: dk)
    end
    t11.call(a, "Root Nav", {
               course_navigation: { text: "Root Course Nav", visibility: "admins", url: "http://rn.example.com/c" },
               account_navigation: { text: "Root Acct Nav", url: "http://rn.example.com/a" },
               user_navigation: { text: "Root User Nav", url: "http://rn.example.com/u" },
               global_navigation: { text: "Root Global", url: "http://rn.example.com/g", icon_url: "http://rn.example.com/i.png" },
               editor_button: { text: "Root Button", icon_url: "http://rn.example.com/b.png", url: "http://rn.example.com/b" }
             })
    t11.call(a, "Root Many", {
               module_menu: { url: "http://m.example.com/1" }, assignment_menu: { url: "http://m.example.com/2" },
               file_menu: { url: "http://m.example.com/3" }, wiki_page_menu: { url: "http://m.example.com/4" },
               discussion_topic_menu: { url: "http://m.example.com/5" }, quiz_menu: { url: "http://m.example.com/6" },
               homework_submission: { url: "http://m.example.com/7" }, link_selection: { url: "http://m.example.com/8" },
               resource_selection: { url: "http://m.example.com/9" }, collaboration: { url: "http://m.example.com/10" },
               post_grades: { url: "http://m.example.com/11" }, course_home_sub_navigation: { url: "http://m.example.com/12" },
               course_settings_sub_navigation: { url: "http://m.example.com/13" }, migration_selection: { url: "http://m.example.com/14" },
               student_context_card: { url: "http://m.example.com/15" }, assignment_selection: { url: "http://m.example.com/16" },
               assignment_index_menu: { url: "http://m.example.com/17" }, assignment_group_menu: { url: "http://m.example.com/18" },
               wiki_index_menu: { url: "http://m.example.com/19" }, discussion_topic_index_menu: { url: "http://m.example.com/20" },
               quiz_index_menu: { url: "http://m.example.com/21" }, module_index_menu: { url: "http://m.example.com/22" },
               module_group_menu: { url: "http://m.example.com/23" }, module_menu_modal: { url: "http://m.example.com/24" },
               module_index_menu_modal: { url: "http://m.example.com/25" }, file_index_menu: { url: "http://m.example.com/26" },
               submission_type_selection: { url: "http://m.example.com/27" }, course_assignments_menu: { url: "http://m.example.com/28" },
               assignment_view: { url: "http://m.example.com/29" }, assignment_edit: { url: "http://m.example.com/30" },
               top_navigation: { url: "http://m.example.com/31" }, conference_selection: { url: "http://m.example.com/32" },
               analytics_hub: { url: "http://m.example.com/33" }, tool_configuration: { url: "http://m.example.com/34" }
             })
    t11.call(a, "Labeled", {
               text: "Labeled Default",
               labels: { "en" => "Labeled EN", "es" => "Etiqueta" },
               course_navigation: { url: "http://lb.example.com/c", labels: { "en" => "Labeled Course EN" } },
               account_navigation: { url: "http://lb.example.com/a", default: "disabled" }
             })
    t11.call(a, "Perms", {
               course_navigation: { text: "Grades Only", url: "http://p.example.com/c", required_permissions: "manage_grades" },
               account_navigation: { text: "Root Only", url: "http://p.example.com/a", root_account_only: true }
             })
    t11.call(a, "Blank", { course_navigation: { text: "Blank Nav", url: "http://b.example.com/c", windowTarget: "_blank", visibility: "members" } })
    t11.call(a, "Disabled Tool", { course_navigation: { text: "Disabled", url: "http://d.example.com/c" } }).update!(workflow_state: "disabled")
    t11.call(a, "Deleted Tool", { course_navigation: { text: "Deleted", url: "http://dd.example.com/c" } }).destroy
    t13.call(a, "LTI13 Root", {
               course_navigation: { text: "LTI13 Course", url: "http://l13.example.com/c", message_type: "LtiResourceLinkRequest" },
               account_navigation: { text: "LTI13 Acct", url: "http://l13.example.com/a", message_type: "LtiResourceLinkRequest" },
               link_selection: { url: "http://l13.example.com/l", message_type: "LtiDeepLinkingRequest" },
               editor_button: { url: "http://l13.example.com/e", message_type: "LtiDeepLinkingRequest", icon_url: "http://l13.example.com/i.png" }
             })
    t11.call(a, "Quizzes 2", { course_navigation: { text: "Quizzes", url: "http://q.example.com/c" } }, tool_id: "Quizzes 2")
    t11.call(a, "Item Banks", { account_navigation: { text: "Item Banks", url: "http://q.example.com/ib" } }, tool_id: "Quizzes 2")
    # LTI 2: a tool proxy in the root with a course_navigation message handler
    pdk = DeveloperKey.create!(name: "pt lti2", redirect_uri: "http://www.example.com/redirect", vendor_code: "com.pt")
    pf = Lti::ProductFamily.create!(vendor_code: "com.pt", product_code: "abc", vendor_name: "acme", root_account: a, developer_key: pdk)
    tp2 = Lti::ToolProxy.create!(context: a, guid: SecureRandom.uuid, shared_secret: "abc", product_family: pf, product_version: "1",
                                 workflow_state: "active", lti_version: "1", name: "PT Proxy", subscription_id: nil,
                                 raw_data: { "enabled_capability" => [], "tool_profile" => { "product_instance" => { "product_info" => { "product_name" => { "default_value" => "PT Proxy" } } } } })
    rh = Lti::ResourceHandler.create!(resource_type_code: "code", name: "PT Handler", tool_proxy: tp2)
    mh = Lti::MessageHandler.create!(message_type: "basic-lti-launch-request", launch_path: "https://lti2.example.com/launch",
                                     resource_handler: rh, tool_proxy: tp2)
    Lti::ResourcePlacement.create!(message_handler: mh, placement: "course_navigation")
    Lti::ToolProxyBinding.create!(context: a, tool_proxy: tp2, enabled: true)
  end
  puts JSON.generate({ a: a.id, tools: ContextExternalTool.order(:id).map { |t| [t.id, t.name, t.workflow_state, t.lti_version] } })
else
  side = ENV.fetch("SIDE")
  sub = a.sub_accounts.create!(name: "Sub Account", default_time_zone: tz ? "Pacific/Honolulu" : nil)
  c = a.courses.create!(name: "Root Course", workflow_state: "available", time_zone: tz ? "America/New_York" : nil)
  c2 = sub.courses.create!(name: "Sub Course", workflow_state: "available")
  c3 = a.courses.create!(name: "Other Course", workflow_state: "available")
  zones = { "pt_teacher" => "Mountain Time (US & Canada)", "pt_student" => "Auckland", "pt_ta" => "Europe/London",
            "pt_subadmin" => "Asia/Tokyo" }
  user = lambda do |name, login|
    login = "#{login}-#{side}@example.com"
    u = User.create!(name:, workflow_state: "registered", time_zone: (zones[name] if tz))
    u.communication_channels.create!(path: login, path_type: "email", workflow_state: "active")
    [u, u.pseudonyms.create!(unique_id: login, account: a)]
  end
  admin, ap = user.call("pt_admin", "pta")
  a.account_users.create!(user: admin)
  subadmin, sap = user.call("pt_subadmin", "ptsa")
  sub.account_users.create!(user: subadmin)
  teacher, tp = user.call("pt_teacher", "ptt")
  student, sp = user.call("pt_student", "pts")
  ta, tap = user.call("pt_ta", "ptta")
  observer, op = user.call("pt_observer", "pto")
  # an empty course (modules home with no modules), a horizon course and a
  # K-5 subject course in a K-5 sub-account
  c4 = a.courses.create!(name: "Empty Course", workflow_state: "available", default_view: "modules", time_zone: tz ? "Asia/Kolkata" : nil)
  c5 = a.courses.create!(name: "Horizon Course", workflow_state: "available", horizon_course: true)
  k5 = a.sub_accounts.create!(name: "K5 Sub")
  k5.settings[:enable_as_k5_account] = { value: true }
  k5.save!
  c6 = k5.courses.create!(name: "K5 Course", workflow_state: "available")
  [c, c2, c4, c5, c6].each do |course|
    course.enroll_teacher(teacher, enrollment_state: "active")
    course.enroll_student(student, enrollment_state: "active")
  end
  [c, c4].each do |course|
    course.enroll_ta(ta, enrollment_state: "active")
    course.enroll_user(observer, "ObserverEnrollment", associated_user_id: student.id, enrollment_state: "active")
  end
  [c, c2, c3, c4, c5, c6, sub, k5].each(&:root_outcome_group)
  # PT_TZ: times that fall on another day, or at a half hour, in some zones
  at = ->(*t) { Time.utc(*t) if tz }
  asg = c.assignments.create!(title: "PT Assignment", points_possible: 10, workflow_state: "published",
                              due_at: at.call(2030, 3, 10, 4, 30), unlock_at: at.call(2030, 3, 1, 23), lock_at: at.call(2030, 3, 20, 5, 59))
  if tz
    c.update!(start_at: Time.utc(2030, 1, 6, 3), conclude_at: Time.utc(2030, 6, 1, 4, 30))
    c.assignments.create!(title: "PT Midnight", points_possible: 1, workflow_state: "published", due_at: Time.utc(2030, 3, 12, 4, 59, 59))
    c.default_section.update!(start_at: Time.utc(2030, 1, 7, 2), end_at: Time.utc(2030, 5, 30, 22))
    c.calendar_events.create!(title: "PT All Day", start_at: Time.utc(2030, 1, 3), end_at: Time.utc(2030, 1, 3), all_day: true)
  end
  c.context_modules.create!(name: "PT Module", unlock_at: at.call(2030, 2, 2, 5, 30))
  c.wiki_pages.create!(title: "PT Page", body: "hi", todo_date: at.call(2030, 2, 3, 1))
  quiz = c.quizzes.create!(title: "PT Quiz", quiz_type: "assignment", due_at: at.call(2030, 3, 11, 0, 15),
                           unlock_at: at.call(2030, 2, 1, 6), lock_at: at.call(2030, 4, 1, 3, 45))
  quiz.quiz_questions.create!(question_data: { question_name: "Q1", question_type: "essay_question", question_text: "why?", points_possible: 1 })
  quiz.generate_quiz_data
  quiz.publish!
  topic = c.discussion_topics.create!(title: "PT Topic", message: "hi", user: teacher, lock_at: at.call(2030, 4, 2, 4))
  c.announcements.create!(title: "PT Announcement", message: "hello", user: teacher)
  data = StringIO.new("hello")
  data.define_singleton_method(:original_filename) { "pt.txt" }
  data.define_singleton_method(:content_type) { "text/plain" }
  file = c.attachments.create!(uploaded_data: data, display_name: "pt.txt")
  ev = c.calendar_events.create!(title: "PT Event", start_at: Time.utc(2030, 1, 1, 12), end_at: Time.utc(2030, 1, 1, 13))
  bank = c.assessment_question_banks.create!(title: "PT Bank")
  rubric = c.rubrics.create!(title: "PT Rubric", user: teacher, data: [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] }])
  rubric.update_with_association(teacher, {}, c, association_object: c, purpose: "bookmark")
  ep = Eportfolio.create!(user: student, name: "PT Portfolio")
  sec = c.default_section
  gcat = c.group_categories.create!(name: "PT Set")
  g = c.groups.create!(name: "PT Group", group_category: gcat)
  g.add_user(student, "accepted")
  if tools
    t11.call(sub, "Sub Tool", {
               course_navigation: { text: "Sub Course Nav", url: "http://s.example.com/c" },
               account_navigation: { text: "Sub Acct Nav", url: "http://s.example.com/a" }
             })
    t11.call(c, "Course Tool", { course_navigation: { text: "Course Nav", url: "http://ct.example.com/c", default: "disabled" } })
    t11.call(c3, "Elsewhere", { course_navigation: { text: "Elsewhere", url: "http://e.example.com/c" }, user_navigation: { url: "http://e.example.com/u" } })
    t11.call(g, "Group Tool", { course_navigation: { text: "Group Nav", url: "http://gt.example.com/c" } }) rescue nil
  end
  puts JSON.generate({ a: a.id, sub: sub.id, c: c.id, c2: c2.id, c3: c3.id, c4: c4.id, c5: c5.id, c6: c6.id, k5: k5.id,
                       g: g.id, asg: asg.id, quiz: quiz.id, topic: topic.id, file: file.id, ev: ev.id, bank: bank.id,
                       rubric: rubric.id, ep: ep.id, sec: sec.id,
                       gcat: gcat.id, admin: admin.id, subadmin: subadmin.id, teacher: teacher.id, student: student.id,
                       ta: ta.id, observer: observer.id,
                       ap: ap.id, sap: sap.id, tp: tp.id, tap: tap.id, sp: sp.id, op: op.id })
end
