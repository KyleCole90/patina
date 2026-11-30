# frozen_string_literal: true
# Table row counts, and rows touched since the setup marker, for measuring
# what a request wrote. Setups call W14Changes.mark at their end.
module W14Changes
  module_function

  def tables
    c = ActiveRecord::Base.connection
    c.tables.reject { |t| t.start_with?("schema_migrations", "ar_internal") }.sort
  end

  def counts
    c = ActiveRecord::Base.connection
    tables.to_h { |t| [t, c.select_value("SELECT COUNT(*) FROM #{c.quote_table_name(t)}").to_i] }
  end

  def mark
    Setting.set("w14_marker", Time.now.utc.to_f.to_s)
    Setting.set("w14_counts", counts.to_json)
  end

  def report
    c = ActiveRecord::Base.connection
    t0 = Time.at(Setting.get("w14_marker", "0").to_f).utc
    before = JSON.parse(Setting.get("w14_counts", "{}"))
    after = counts
    grown = after.filter_map { |t, n| [t, before[t], n] if before[t] != n && t != "settings" }
    touched = tables.filter_map do |t|
      next unless c.column_exists?(t, :updated_at)

      n = c.select_value("SELECT COUNT(*) FROM #{c.quote_table_name(t)} WHERE updated_at > #{c.quote(t0)}").to_i
      [t, n] if n.positive? && t != "settings"
    end
    { grown:, touched: }
  end
end
