# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  Assignment.where(context_id: ids["course"]).order(:id).map do |a|
    jobs = Delayed::Job.where(singleton: "assignment:auto_peer_review:#{a.id}").map do |j|
      j.attributes.slice("tag", "priority", "run_at", "max_attempts", "queue", "strand", "next_in_strand", "shard_id")
       .merge("handler" => j.handler.gsub(/\b#{a.id}\b/, "ID"))
    end
    [a.title, a.peer_reviews, a.automatic_peer_reviews, jobs]
  end
end
if state["rails"] == state["rust"]
  puts "STATE_OK #{state["rails"].to_json[0, 600]}"
else
  puts "STATE_DIFF rails=#{state["rails"].to_json}\n rust=#{state["rust"].to_json}"
end
