# Runs under `rails runner` after world.rb (see run.sh). Calls the Ruby API
# serializers on a sample of (object, viewer, includes) cases and writes one
# JSON line per case to $OUT/<kind>.jsonl:
#
#   {"kind": "user", "viewer": 5, "string_ids": false, "args": {...}, "json": "<the body>"}
#
# `json` is what `render json:` writes: json_cast (string ids when the
# Accept header asks) and ActiveSupport::JSON.encode. Each kind lives in
# cases/<file>.rb and calls `kind(name) { |c| ... }`; c.emit records one
# case into $OUT/<name>.jsonl, so recording one kind leaves the others.
require "json"

OUT_DIR = ENV.fetch("OUT")
R = Random.new(Integer(ENV.fetch("SERIALIZER_SEED", "4242")) + 11)
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

# A controller instance with a request, so url helpers, avatar urls and
# json_cast behave as they do in a request.
def host_for(controller_class, string_ids)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host
end

class Case
  attr_reader :count

  def initialize(kind, controller_class, out)
    @kind = kind
    @out = out
    @controller_class = controller_class
    @count = 0
  end

  # Runs `block` with a fresh host (no memoized permissions) as the viewer
  # and records what it returns.
  def emit(viewer_id, args)
    string_ids = R.rand < 0.3
    AdheresToPolicy::Cache.clear
    RequestCache.clear
    viewer = viewer_id && User.find(viewer_id)
    host = host_for(@controller_class, string_ids)
    host.instance_variable_set(:@current_user, viewer)
    value = yield(host, viewer)
    json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
    @out.puts({ kind: @kind, viewer: viewer_id, string_ids:, args:, json: }.to_json)
    @count += 1
  rescue => e
    warn "#{@kind} #{args.inspect}: #{e.class}: #{e.message}\n  #{e.backtrace.first(4).join("\n  ")}"
  end
end

def kind(name, controller_class = CoursesController)
  File.open(File.join(OUT_DIR, "#{name}.jsonl"), "w") do |out|
    c = Case.new(name, controller_class, out)
    yield c
  end
  puts "#{name}: recorded"
end

def sample(list, n) = list.sample([n, list.size].min, random: R)

# viewers: everyone enrolled in or administering the course, plus outsiders
def viewers_for(course)
  enrolled = course.enrollments.pluck(:user_id)
  admins = AccountUser.where(account_id: course.account.account_chain_ids + [Account.site_admin.id]).pluck(:user_id)
  (enrolled + admins + sample(User.pluck(:id), 3)).uniq.sort
end

Dir[File.join(__dir__, "cases", ENV.fetch("KINDS", "*") + ".rb")].each { |f| load f }
