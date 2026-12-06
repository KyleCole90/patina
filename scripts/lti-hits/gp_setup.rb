# Gate 1 fixtures for lti_api#grade_passback and #legacy_grade_passback:
# one world per server ("rails", "rust"), so each side's writes start
# from the same state. Prints one JSON line.
def world(tag)
  account = Account.default
  course = Course.create!(name: "gp #{tag}", account:, workflow_state: "available")
  student = User.create!(name: "gp student #{tag}")
  student.pseudonyms.create!(unique_id: "gp-#{tag}-#{SecureRandom.hex(4)}@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account:)
  course.enroll_student(student, enrollment_state: "active")
  other = User.create!(name: "gp other #{tag}")
  course.enroll_student(other, enrollment_state: "active").destroy
  teacher = User.create!(name: "gp teacher #{tag}")
  course.enroll_teacher(teacher, enrollment_state: "active")
  tool = course.context_external_tools.create!(shared_secret: "test_secret", consumer_key: "test_key", name: "gp tool #{tag}", domain: "example.com")
  tool2 = course.context_external_tools.create!(shared_secret: "test_secret", consumer_key: "test_key", name: "gp tool2 #{tag}", url: "http://other.example.org/x")
  w = { course: course.id, student: student.id, other: other.id, teacher: teacher.id, tool: tool.id, tool2: tool2.id }
  [["points", 20, "points"], ["pf", 0, "pass_fail"], ["pct", 10, "percent"], ["nopts", nil, "percent"], ["zero", 0, "percent"],
   ["pts2", 20, "points"], ["pts3", 20, "points"], ["letter", 10, "letter_grade"], ["moved", 20, "points"], ["unpub", 20, "points"]].each do |key, pp, gt|
    a = course.assignments.create!(title: "gp #{key} #{tag}", submission_types: "external_tool", points_possible: pp, grading_type: gt)
    tag_ = a.build_external_tool_tag(url: key == "moved" ? "http://elsewhere.test/one" : "http://example.com/one")
    tag_.content_type = "ContextExternalTool"
    tag_.save!
    a.unpublish! if key == "unpub"
    w[:"a_#{key}"] = a.id
  end
  key = tool.shard.settings[:encryption_key]
  w.keys.grep(/^a_/).each do |k|
    [[:student, "sid"], [:other, "oid"], [:teacher, "tid"]].each do |u, n|
      payload = [tool.id, course.id, w[k], w[u]].join("-")
      w[:"#{n}_#{k.to_s.delete_prefix("a_")}"] = "#{payload}-#{Canvas::Security.hmac_sha1(payload, key)}"
    end
  end
  payload = [tool2.id, course.id, w[:a_points], student.id].join("-")
  w[:sid_tool2] = "#{payload}-#{Canvas::Security.hmac_sha1(payload, key)}"
  w[:sid_badsig] = [tool.id, course.id, w[:a_points], student.id, "deadbeef"].join("-")
  w
end
puts({ rails: world("rails"), rust: world("rust") }.to_json)
