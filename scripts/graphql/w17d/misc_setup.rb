# frozen_string_literal: true
# Gate 1 fixtures: user preferences YAML (nil, a disallowed class, a
# HashWithIndifferentAccess), grading standard data shapes and versions.
require "json"
tag = "w17m_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |name|
  u = User.create!(name: "#{tag} #{name}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{name}@example.com", account: Account.default)
  [u, p]
end
out = {}
prefs = {
  "nil" => "--- \n",
  "bad" => "--- !ruby/object:W17dNoSuchClass\na: 1\n",
  "plain" => "---\n:discussions_splitscreen_view: false\n"
}
%w[rails rust].each do |side|
  out[side] = {}
  prefs.each do |k, raw|
    u, p = mk.call("#{k}_#{side}")
    User.where(id: u.id).update_all(["preferences = ?", raw])
    out[side][k] = { "uid" => u.id, "pid" => p.id }
  end
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
outsider, op = mk.call("outsider")
shapes = {
  "v2" => ["---\n- - A\n  - 0.9\n- - B\n  - 0.8\n- - F\n  - 0.0\n", 2],
  "v1" => ["---\n- - A\n  - 0.9\n- - B\n  - 0.8\n- - F\n  - 0.0\n", 1],
  "v1big" => ["---\n- - A\n  - !ruby/object:BigDecimal 18:0.94e0\n- - B\n  - 0.83\n- - C\n  - 0.72\n- - F\n  - 0\n", 1],
  "vnil" => ["---\n- - A\n  - 0.9\n", nil],
  "v3" => ["---\n- - A\n  - 0.9\n", 3],
  "hash" => ["---\nA: 0.9\nB: 0.5\n", 2],
  "nilname" => ["---\n- - \n  - 0.9\n- - 7\n  - \n", 2],
  "nildata" => [nil, 2],
  "nilyaml" => ["--- \n", 1],
  "v1empty" => ["--- []\n", 1],
  "sym" => ["---\n- - :A\n  - 1\n", 2]
}
out["gs"] = {}
shapes.each do |k, (raw, ver)|
  course = Course.create!(name: "#{tag} #{k}", account: Account.default, workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  gs = GradingStandard.create!(context: course, title: "#{tag} #{k}", data: [["A", 0.9], ["F", 0.0]])
  course.assignments.create!(title: "#{tag} #{k}", grading_type: "letter_grade", points_possible: 10, grading_standard_id: gs.id, workflow_state: "published")
  GradingStandard.where(id: gs.id).update_all(["data = ?, version = ?", raw, ver])
  out["gs"][k] = course.id
end
out.merge!("teacher_pid" => tp.id, "student_pid" => sp.id, "student" => student.id, "outsider_pid" => op.id)
puts JSON.generate(out)
