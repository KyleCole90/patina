# frozen_string_literal: true

# RSpec formatter: one line per example, `id<TAB>start<TAB>finish` in epoch
# seconds, so server log lines can be matched to the example that sent them.
# parallel-specs.sh loads it with --require and --format ExampleTimes.
class ExampleTimes
  RSpec::Core::Formatters.register self, :example_started, :example_finished

  def initialize(output)
    @output = output
  end

  def example_started(_notification)
    @started = Time.now.to_f
  end

  def example_finished(notification)
    @output.puts "#{notification.example.id.delete_prefix("./")}\t#{@started}\t#{Time.now.to_f}"
    @output.flush
  end
end
