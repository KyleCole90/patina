# frozen_string_literal: true

# Records Ruby's JSON output for module_json and module_item_json to $OUT/<kind>.jsonl.
require "json"
require "active_support/testing/time_helpers"
extend ActiveSupport::Testing::TimeHelpers

OUT_DIR = ENV.fetch("OUT")
R = Random.new(Integer(ENV.fetch("SERIALIZER_SEED", "4242")) + 31)
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

def host_for(controller_class, string_ids, frame_external_urls: false)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  qs = frame_external_urls ? "?frame_external_urls=true" : ""
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x#{qs}", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host
end

world = JSON.parse(File.read(File.join(File.dirname(OUT_DIR), "world.json")))
course = Course.find(world["courses"].first)
viewers = world["users"] + [nil]
modules = ContextModule.where(id: world["modules"]).order(:id).to_a
tags = ContentTag.where(id: world["tags"]).order(:id).to_a
progs = world["progressions"]

def emit(out, kind, controller_class, viewer_id, args, string_ids: nil, frame_external_urls: false)
  string_ids = (R.rand < 0.35) if string_ids.nil?
  AdheresToPolicy::Cache.clear
  RequestCache.clear
  viewer = viewer_id && User.find(viewer_id)
  host = host_for(controller_class, string_ids, frame_external_urls:)
  host.instance_variable_set(:@current_user, viewer)
  frozen_t = Time.now.utc.change(usec: 0)
  now = frozen_t.iso8601
  value = nil
  travel_to(frozen_t) { value = yield(host, viewer) }
  json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
  out.puts({ kind:, viewer: viewer_id, string_ids:, now:, args:, json: }.to_json)
end

MODULE_SHAPES = [
  { includes: [], can_view_published: false, can_have_estimated_time: false, can_have_requirement_count: false },
  { includes: %w[items], can_view_published: true, can_have_estimated_time: false, can_have_requirement_count: true },
  { includes: %w[items estimated_durations], can_view_published: true, can_have_estimated_time: true, can_have_requirement_count: true },
  { includes: %w[items], can_view_published: false, search_term: "Homework", can_have_estimated_time: false, can_have_requirement_count: false },
  { includes: %w[items], can_view_published: false, search_term: "NoMatchXYZ", can_have_estimated_time: false, can_have_requirement_count: false },
  { includes: %w[items content_details], can_view_published: true, can_have_estimated_time: false, can_have_requirement_count: false }
].freeze

File.open(File.join(OUT_DIR, "module.jsonl"), "w") do |out|
  modules.each_with_index do |mod, midx|
    viewers.each_with_index do |vid, vidx|
      MODULE_SHAPES.each_with_index do |shape, sidx|
        next unless (midx + vidx + sidx) % 2 == 0

        prog_id = (vid == world["users"][1]) ? progs[mod.id.to_s] : nil
        args = shape.merge(course_id: course.id, module_id: mod.id, progression_id: prog_id)
        emit(out, "module", ContextModulesApiController, vid, args) do |host, viewer|
          host.instance_variable_set(:@context, course)
          m = ContextModule.find(mod.id)
          p = prog_id ? ContextModuleProgression.find(prog_id) : nil
          opts = {
            can_view_published: shape[:can_view_published],
            can_have_estimated_time: shape[:can_have_estimated_time],
            can_have_requirement_count: shape[:can_have_requirement_count]
          }
          opts[:search_term] = shape[:search_term] if shape[:search_term]
          host.send(:module_json, m, viewer, nil, p, shape[:includes], opts)
        end
      end
    end
  end
end
puts "module: recorded"

ITEM_SHAPES = [
  { includes: [], can_view_published: false, can_have_estimated_time: false, frame_external_urls: false },
  { includes: [], can_view_published: true, can_have_estimated_time: false, frame_external_urls: true },
  { includes: %w[content_details], can_view_published: true, can_have_estimated_time: false, frame_external_urls: false },
  { includes: %w[estimated_durations], can_view_published: false, can_have_estimated_time: true, frame_external_urls: false }
].freeze

File.open(File.join(OUT_DIR, "module_item.jsonl"), "w") do |out|
  tags.each_with_index do |tag, tidx|
    viewers.each_with_index do |vid, vidx|
      shape = ITEM_SHAPES[(tidx + vidx) % ITEM_SHAPES.size]
      prog_id = (vid == world["users"][1]) ? progs[tag.context_module_id.to_s] : nil
      args = shape.merge(
        course_id: course.id,
        module_id: tag.context_module_id,
        tag_id: tag.id,
        progression_id: prog_id
      )
      emit(out, "module_item", ContextModuleItemsApiController, vid, args,
           frame_external_urls: shape[:frame_external_urls]) do |host, viewer|
        host.instance_variable_set(:@context, course)
        t = ContentTag.find(tag.id)
        m = ContextModule.find(tag.context_module_id)
        p = prog_id ? ContextModuleProgression.find(prog_id) : nil
        opts = {
          can_view_published: shape[:can_view_published],
          can_have_estimated_time: shape[:can_have_estimated_time]
        }
        host.send(:module_item_json, t, viewer, nil, m, p, shape[:includes], opts)
      end
    end
  end
end
puts "module_item: recorded"
