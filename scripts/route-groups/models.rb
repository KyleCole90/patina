# Runs under `rails runner`. Prints CLASS\tTABLE\tSOURCE_FILE for every ActiveRecord model.
Rails.application.eager_load!
ActiveRecord::Base.descendants.each do |k|
  next if k.abstract_class? || k.name.nil?
  file = Object.const_source_location(k.name)&.first.to_s.delete_prefix("/usr/src/app/")
  puts [k.name, k.table_name, file].join("\t")
end
