ids[:user_id] = user.id
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
def gate_cookie(store, session)
  "_normandy_session=#{Rack::Utils.escape(store.send(:marshal, session.merge("session_id" => SecureRandom.hex(16)), expire_after: 1.day))}"
end
ids[:logout] = gate_cookie(store, { "flash" => { "flashes" => { "logged_out" => true }, "discard" => [] } })
ids[:notice] = gate_cookie(store, { "flash" => { "flashes" => { "notice" => ["a", "b"] }, "discard" => [] } })
ids[:other_state] = gate_cookie(store, { "return_to" => "/courses", "require_terms" => true })
["not-an-id", "999999999"].each do |key|
  ids[key] = gate_cookie(store, { "oauth2" => { client_id: key, redirect_uri: "https://example.org", scopes: [] } })
end
root.enable_feature!(:password_complexity)
root.settings[:password_policy] = { common_passwords_attachment_id: 999999, minimum_character_length: 8 }
root.save!
ids[:dict_key] = ["common_passwords:{#{root.global_id}}", 999999].cache_key
[true, false].each do |public_course|
  course = root.courses.create!(name: "Modules", is_public: public_course, workflow_state: "available")
  ids[public_course ? :public_course : :private_course] = course.id
end
