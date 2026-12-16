require 'yaml'
time = Time.utc(2025,6,1,12,0,0,123456)
["UTC","America/Denver"].each do |name|
  zone = ActiveSupport::TimeZone[name]
  ["utc","time"].each do |field|
    raw = Psych.dump({field => time, "zone" => zone}).sub("---", "--- !ruby/object:ActiveSupport::TimeWithZone")
    puts [raw, Psych.dump(YAML.load(raw))].to_json
  end
end
