# Appended to w25-assignments/seed.rb before printing the fixture IDs.
out[:future] = course.assignments.create!(title: "Open later", points_possible: 12.5, submission_types: "online_text_entry",
  unlock_at: Time.utc(2026, 6, 1), due_at: Time.utc(2026, 6, 4), lock_at: Time.utc(2026, 6, 5), workflow_state: "published").id
%w[timed unpublished].each do |kind|
  assignment = course.assignments.create!(title: kind, submission_types: "online_upload", workflow_state: "published")
  cm = course.context_modules.create!(name: "Unit <A> & B", unlock_at: Time.utc(2026, 6, 1))
  cm.add_item(type: "assignment", id: assignment.id)
  cm.unpublish! if kind == "unpublished"
  out[kind] = assignment.id
end
a = tool_asg(course, tool, "Tool rubric")
rubric_for(course, "Tool criteria", 10).associate_with(a, course, purpose: "grading", use_for_grading: true)
out[:tool_rubric] = a.id
a = tool_asg(course, tool, "Tool graded")
a.grade_student(users["stu"], grade: "7", grader: users["teach"])
out[:graded] = a.id
Account.site_admin.enable_feature!(:enhanced_rubrics_assignments)
enh = root.courses.create!(name: "Enhanced", workflow_state: "available")
enh.enable_feature!(:enhanced_rubrics)
enh.enroll_teacher(users["teach"], enrollment_state: "active")
enh.enroll_student(users["stu"], enrollment_state: "active")
et = enh.context_external_tools.create!(name: "Enhanced tool", consumer_key: "key", shared_secret: "secret", url: "https://tool.example.com/launch", privacy_level: "anonymous")
ea = tool_asg(enh, et, "Enhanced rubric")
rubric_for(enh, "Enhanced criteria", 10).associate_with(ea, enh, purpose: "grading", use_for_grading: true)
out[:enh] = enh.id
out[:enh_tool] = ea.id
a2tool = a2c.context_external_tools.create!(name: "A2 Tool", consumer_key: "key", shared_secret: "secret",
  url: "https://a2.example.com/launch", settings: { selection_width: 720, selection_height: 540 })
out[:a2_tool] = tool_asg(a2c, a2tool, "A2 tool").id
out[:a2_locked] = tool_asg(a2c, a2tool, "A2 locked", unlock_at: Time.utc(2026, 6, 1)).id
out[:mod_item] = course.context_modules.create!(name: "Tools").add_item(type: "assignment", id: out[:tool_plain]).id
Account.site_admin.enable_feature!(:new_quizzes_navigation_updates)
[course, enh].each do |c|
  quiz = c.context_external_tools.create!(name: "Quiz", consumer_key: "key", shared_secret: "secret",
    tool_id: "Quizzes 2", url: "https://quiz.example.com/launch")
  out[c == course ? :quiz : :native] = tool_asg(c, quiz, "Quiz assignment").id
end
enh.enable_feature!(:new_quizzes_native_experience)
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
session = { "session_id" => SecureRandom.hex(16), "return_to" => "/courses", "require_terms" => true,
            "flash" => { "flashes" => { "notice" => "Prior notice" }, "discard" => [] } }
out[:terms_cookie] = "_normandy_session=#{Rack::Utils.escape(store.send(:marshal, session, expire_after: 1.day))}"
session.delete("require_terms")
session["microfrontend_overrides"] = { "editor" => "https://example.com/assets" }
out[:cookie] = "_normandy_session=#{Rack::Utils.escape(store.send(:marshal, session, expire_after: 1.day))}"
puts out.to_json
