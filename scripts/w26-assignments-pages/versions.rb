%w[values mismatch array].each do |key|
  a = course.assignments.create!(title: key, workflow_state: "published", due_at: Time.utc(2026, 5, 8, 11))
  case key
  when "values"
    a.update_columns(ab_guid: ["a,b", 'a"b', 'x\\y', "NULL", "", nil],
                     settings: { "example" => [true, 5, "words", nil] })
  when "mismatch"
    Assignment.connection.execute("UPDATE public.assignments SET integration_data = '--- []' WHERE id = #{a.id}")
  when "array"
    Assignment.connection.execute("UPDATE public.assignments SET allowed_extensions = '--- {}' WHERE id = #{a.id}")
  end
  out[key] = a.id
end
puts out.to_json
