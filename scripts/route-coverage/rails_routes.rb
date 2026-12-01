# Runs under `rails runner`. Prints VERB\tPATH\tCONTROLLER#ACTION for
# every route in the app's route set (engines excluded).
routes = Rails.application.routes
Rails.application.reload_routes! if routes.routes.empty?
routes.routes.each do |r|
  d = r.defaults
  next unless d[:controller]
  verbs = r.verb.to_s.split("|")
  verbs = ["ANY"] if verbs.empty?
  path = r.path.spec.to_s.sub("(.:format)", "")
  verbs.each { |v| puts [v, path, "#{d[:controller]}##{d[:action]}"].join("\t") }
end
