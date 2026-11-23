# Records Ruby's JSON output for discussion topics, entries, and external feeds
# to $OUT/<kind>.jsonl for byte-for-byte differential verification.
require "json"
require "active_support/testing/time_helpers"
extend ActiveSupport::Testing::TimeHelpers

OUT_DIR = ENV.fetch("OUT")
R = Random.new(Integer(ENV.fetch("SERIALIZER_SEED", "4242")) + 31)
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

def host_for(controller_class, string_ids)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host.params[:include] = []
  host
end

class Case
  include ActiveSupport::Testing::TimeHelpers

  def initialize(kind, controller_class, out)
    @kind = kind
    @out = out
    @controller_class = controller_class
  end

  def emit(viewer_id, args, string_ids: nil)
    string_ids = (R.rand < 0.35) if string_ids.nil?
    AdheresToPolicy::Cache.clear
    RequestCache.clear
    viewer = viewer_id && User.find(viewer_id)
    host = host_for(@controller_class, string_ids)
    host.instance_variable_set(:@current_user, viewer)
    frozen_t = Time.now.utc.change(usec: 0)
    now = frozen_t.iso8601
    value = nil
    travel_to(frozen_t) { value = yield(host, viewer) }
    json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
    @out.puts({ kind: @kind, viewer: viewer_id, string_ids:, now:, args:, json: }.to_json)
  rescue => e
    warn "#{@kind} #{args.inspect}: #{e.class}: #{e.message}\n  #{e.backtrace.first(4).join("\n  ")}"
  end
end

def kind(name, controller_class)
  File.open(File.join(OUT_DIR, "#{name}.jsonl"), "w") do |out|
    c = Case.new(name, controller_class, out)
    yield c
  end
  puts "#{name}: recorded"
end

world = JSON.parse(File.read(File.join(File.dirname(OUT_DIR), "world.json")))
viewers = world["users"] + [nil]
topics = DiscussionTopic.where(id: world["topics"]).order(:id).to_a
entries = DiscussionEntry.where(id: world["entries"]).order(:id).to_a
feeds = ExternalFeed.where(id: world["external_feeds"]).order(:id).to_a

TOPIC_SHAPES = [
  { include_assignment: true, include_sections: false, include_sections_user_count: false, include_context_code: false, plain_messages: false, text_only: false, root_topic_fields: [] },
  { include_assignment: true, include_sections: true, include_sections_user_count: true, include_context_code: false, plain_messages: true, text_only: false, root_topic_fields: %w[delayed_post_at lock_at] },
  { include_assignment: false, include_sections: true, include_sections_user_count: true, include_context_code: true, plain_messages: false, text_only: true, user_can_moderate: false, root_topic_fields: [] },
  { include_assignment: true, include_all_dates: true, include_overrides: true, exclude_assignment_description: true, include_sections: false, include_sections_user_count: false, include_context_code: false, root_topic_fields: [] }
].freeze

kind("discussion_topic", DiscussionTopicsController) do |c|
  topics.each_with_index do |topic, idx|
    viewers.each_with_index do |vid, vidx|
      shape = TOPIC_SHAPES[(idx + vidx) % TOPIC_SHAPES.size].dup
      args = shape.merge(topic: topic.id, context_type: topic.context_type, context_id: topic.context_id)
      c.emit(vid, args) do |host, viewer|
        ctx = topic.context
        host.instance_variable_set(:@context, ctx)
        if ctx.is_a?(Course) && viewer
          enr = ctx.enrollments.where(user_id: viewer.id, workflow_state: %w[active invited completed creation_pending]).order(:id).first
          host.instance_variable_set(:@context_enrollment, enr)
        end
        t = DiscussionTopic.find(topic.id)
        opts = {
          include_assignment: shape[:include_assignment],
          include_all_dates: shape[:include_all_dates] || false,
          include_overrides: shape[:include_overrides] || false,
          exclude_assignment_description: shape[:exclude_assignment_description] || false,
          include_sections: shape[:include_sections],
          include_sections_user_count: shape[:include_sections_user_count],
          include_context_code: shape[:include_context_code],
          plain_messages: shape[:plain_messages] || false,
          text_only: shape[:text_only] || false,
          root_topic_fields: (shape[:root_topic_fields] || []).map(&:to_sym)
        }
        opts[:user_can_moderate] = shape[:user_can_moderate] if shape.key?(:user_can_moderate)
        host.send(:discussion_topic_api_json, t, ctx, viewer, nil, opts)
      end
    end
  end
end

ENTRY_SHAPES = [
  { includes: %w[user_name subentries display_user] },
  { includes: %w[user_name display_user] },
  { includes: %w[display_user] },
  { includes: %w[user_name] }
].freeze

kind("discussion_entry", DiscussionTopicsApiController) do |c|
  entries.each_with_index do |entry, idx|
    topic = entry.discussion_topic
    viewers.each_with_index do |vid, vidx|
      shape = ENTRY_SHAPES[(idx + vidx) % ENTRY_SHAPES.size]
      args = shape.merge(entry: entry.id, context_type: topic.context_type, context_id: topic.context_id)
      c.emit(vid, args) do |host, viewer|
        ctx = topic.context
        host.instance_variable_set(:@context, ctx)
        e = DiscussionEntry.find(entry.id)
        host.send(:discussion_entry_api_json, [e], ctx, viewer, nil, shape[:includes].map(&:to_sym)).first
      end
    end
  end
end

kind("external_feed", ExternalFeedsController) do |c|
  feeds.each do |feed|
    [world["users"].first, nil].each do |vid|
      c.emit(vid, { external_feed: feed.id }) do |host, viewer|
        f = ExternalFeed.find(feed.id)
        host.send(:external_feed_api_json, f, f.context, viewer, nil)
      end
    end
  end
end
