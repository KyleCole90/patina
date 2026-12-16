# frozen_string_literal: true

# Run with rails runner on a disposable test DB after yaml-compat/seed.rb.
# Keep the corpus local. Serialized fields can contain credentials.
require "json"

db = ActiveRecord::Base.connection
columns = db.select_rows(<<~SQL)
  SELECT c.table_name, c.column_name
  FROM information_schema.columns c
  JOIN information_schema.tables t USING (table_schema, table_name)
  WHERE c.table_schema = 'public' AND t.table_type = 'BASE TABLE'
    AND c.data_type IN ('text', 'character varying', 'character')
  ORDER BY 1, 2
SQL
counts = Hash.new(0)
File.open(ENV.fetch("YAML_CORPUS"), "w", 0o600) do |file|
  columns.each do |table, column|
    name = db.quote_column_name(column)
    source = "#{table}.#{column}"
    db.select_values("SELECT DISTINCT #{name} FROM #{db.quote_table_name(table)} WHERE #{name} LIKE '---%'").each do |yaml|
      begin
        expected = Psych.dump(YAML.load(yaml))
        file.puts JSON.generate([source, yaml, expected, nil])
      rescue StandardError => e
        file.puts JSON.generate([source, yaml, nil, e.class.name])
      end
      counts[source] += 1
    end
  end
end
abort "No YAML columns found" if counts.empty?
puts JSON.generate(scanned: columns.size, sources: counts)
