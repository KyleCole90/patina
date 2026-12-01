# Seeds canvas_test_$SLOT for gate 1 of lti_api#turnitin_outcomes_placement:
# per server, a tool, an assignment tagged to it (turnitin on, and off) and a
# student's legacy lis_result_sourcedid, as lti_api_spec builds them.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  student = User.create!(name: "TT Student")
  course = Account.default.courses.create!(name: "TT #{tag}", workflow_state: "available")
  course.enroll_student(student, enrollment_state: "active")
  tool = course.context_external_tools.new(name: "bob", consumer_key: "bob", shared_secret: "bob", tool_id: "some_tool", privacy_level: "public")
  tool.url = "http://www.example.com/basic_lti"
  tool.save!
  mk = lambda do |on|
    a = course.assignments.create!(title: "TT #{on}", points_possible: 10)
    t = a.build_external_tool_tag(url: tool.url)
    t.content_type = "ContextExternalTool"
    t.content_id = tool.id
    t.save!
    a.update!(turnitin_enabled: true) if on
    a
  end
  on, off = mk.call(true), mk.call(false)
  enc = ->(a) { Lti::LtiOutboundAdapter.new(tool, student, course).encode_source_id(a) }
  out[side] = { tool: tool.id, on: on.id, off: off.id, sid_on: enc.call(on), sid_off: enc.call(off), course: course.id, user: student.id }
end
puts JSON.generate(out)
