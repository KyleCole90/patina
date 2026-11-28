# frozen_string_literal: true
stamp = /\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC/
ARGV[0].split(",").map(&:to_i).each do |cid|
  c = Course.find(cid)
  puts({ course: cid, body: c.syllabus_body,
         settings: ActiveRecord::Base.connection.select_value("SELECT settings FROM public.courses WHERE id = #{cid}")&.gsub(stamp, "<stamp>"),
         versions: Version.where(versionable: c).order(:number).map { |v| [v.number, v.yaml.gsub(stamp, "<stamp>").gsub(/user_id: \d+/, "user_id: <u>")] } }.to_json)
end
