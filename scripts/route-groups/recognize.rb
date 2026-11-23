# Runs under `rails runner`. Reads "METHOD\tPATH" lines on stdin and prints
# METHOD\tPATH\tTEMPLATE\tCONTROLLER\tACTION, using the app's own router.
routes = Rails.application.routes
Rails.application.reload_routes! if routes.routes.empty?
$stdin.each_line do |line|
  meth, path = line.chomp.split("\t", 2)
  req = ActionDispatch::Request.new(Rack::MockRequest.env_for(path, method: meth))
  hit = ["UNROUTED", "-", "-"]
  routes.router.recognize(req) do |route, params|
    hit = [route.path.spec.to_s.sub("(.:format)", ""), params[:controller] || "(#{route.app.class.name})", params[:action] || "-"]
    break
  end
  puts [meth, path, *hit].join("\t")
end
