root.settings[:provision] = { "outcomes" => { consumer_key: "gate", jwt_secret: "gate-secret", domain: "clone.fake.test" } }
root.save!
out[:source] = course.assignments.create!(title: "Copy from", submission_types: "online_text_entry").id
%w[accepted malformed unavailable].each do |mode|
  target = course.assignments.create!(title: mode, points_possible: 5, submission_types: "online_text_entry")
  target.update_column(:workflow_state, "failed_to_clone_outcome_alignment")
  out[mode] = target.id
end
puts out.to_json
