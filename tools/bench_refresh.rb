# frozen_string_literal: true

# Refreshes the head-to-head numbers the site publishes
# (rhoella.github.io/src/lib/benchmarks.ts) from a QUIET host
# (rhoella-rs#114). GitHub-hosted runners swing ±30-50% absolute (the
# ratios hold), so a local-host refresh is the protocol when the owner's
# machine is idle — this tool enforces the idleness, runs the bench with
# the site's own command, reads the criterion medians out of
# target/criterion, and prints the finished BENCHMARKS block for the
# site file (it never edits the site repo itself).
#
#   ruby tools/bench_refresh.rb              # load gate + full run (criterion defaults)
#   ruby tools/bench_refresh.rb --quick      # shortened criterion flags (--warm-up-time 1 --measurement-time 3 --sample-size 20)
#   ruby tools/bench_refresh.rb --parse-only # no run: print the block from existing target/criterion
#   ruby tools/bench_refresh.rb --force      # run even when the host is loaded
#   ruby tools/bench_refresh.rb --max-load 3.0 --host "label" --out fragment.ts
#   ruby tools/bench_refresh.rb --parse-only --scaling --out scaling-refresh.ts
#
# The load gate reads the 1-minute load average and refuses when it is
# above half the core count (--max-load overrides the threshold).
# --baseline NAME reads the estimates of a named criterion baseline
# (`--save-baseline NAME` in bench.yml) instead of the default `new`.
# --scaling emits the SCALING block instead of BENCHMARKS (rhoella-rs#176):
# the parse → bundle corpus sizes (8 / 200 / 2,000 / 20,000 messages) and
# the format-all row from benches/scaling.rs. The corpus sizes are read
# from criterion's benchmark.json throughput record (the harness's own
# Throughput::Bytes / Throughput::Elements), not repeated here.
# The cross-engine gate (rhoella <= fluent-rs on every head-to-head
# row) is the paired measurement in examples/paired.rs, run by
# bench.yml — criterion measures the engines in separate runs, which
# flips ties when the runner drifts.

require "etc"
require "date"
require "json"
require "optparse"

ROOT = File.expand_path("..", __dir__)

options = { quick: false, parse_only: false, force: false, max_load: nil, host: nil, out: nil,
            baseline: "new", scaling: false }
OptionParser.new do |opts|
  opts.banner = "Usage: ruby tools/bench_refresh.rb [options]"
  opts.on("--quick", "shortened criterion flags (the CI-gate args)") { options[:quick] = true }
  opts.on("--parse-only", "do not run; read the existing target/criterion") { options[:parse_only] = true }
  opts.on("--force", "skip the load gate") { options[:force] = true }
  opts.on("--max-load LOAD", Float, "1-minute load threshold (default: cores / 2)") { |v| options[:max_load] = v }
  opts.on("--host LABEL", "host label for the block (default: OS + CPU)") { |v| options[:host] = v }
  opts.on("--out FILE", "write the block to FILE as well as stdout") { |v| options[:out] = v }
  opts.on("--baseline NAME", "read the criterion baseline NAME (default: new)") { |v| options[:baseline] = v }
  opts.on("--scaling", "emit the SCALING block (parse scaling and format-all) instead of BENCHMARKS") { options[:scaling] = true }
end.parse!

def load_average
  if File.readable?("/proc/loadavg")
    File.read("/proc/loadavg").split.first.to_f
  else
    out = `sysctl -n vm.loadavg 2>/dev/null`.strip
    out[/[\d.]+/].to_f
  end
end

def cpu_brand
  if RUBY_PLATFORM.include?("darwin")
    `sysctl -n machdep.cpu.brand_string 2>/dev/null`.strip
  else
    File.readable?("/proc/cpuinfo") ? File.read("/proc/cpuinfo")[/^model name\s*:\s*(.*)$/, 1].to_s : ""
  end
end

def default_host
  arch = `uname -m`.strip
  brand = cpu_brand
  if RUBY_PLATFORM.include?("darwin")
    version = `sw_vers -productVersion 2>/dev/null`.strip
    base = "macOS #{version} (#{arch})"
  else
    base = "Linux (#{arch})"
  end
  brand.empty? ? base : "#{base} — #{brand}"
end

# The site's rows (same labels, order and notes as
# rhoella.github.io/src/lib/benchmarks.ts): [group, bench, rhoella dir,
# fluent-rs dir]. The dirs are the criterion benchmark-group directories
# under target/criterion (criterion maps "/" in bench ids to "_").
ROWS = [
  ["parse → bundle", "8 messages (282 B)", "head2head_parse/rhoella_bundle_small", "head2head_parse/fluent-rs_bundle_small", nil],
  ["parse → bundle", "200 messages (15.9 KB)", "head2head_parse/rhoella_bundle_large-200-messages", "head2head_parse/fluent-rs_bundle_large-200-messages", nil],
  ["format", "variables — Hello, { $who }!", "head2head_format/rhoella_variables", "head2head_format/fluent-rs_variables", nil],
  ["format", "plural select — { $count -> [one] … *[other] … }", "head2head_format/rhoella_select", "head2head_format/fluent-rs_select",
   "the CLDR rules compile once into a condition tree in the context layer (rhoella-rs#101)"],
  ["format", "term reference — { -term }", "head2head_format/rhoella_term", "head2head_format/fluent-rs_term", nil],
  ["format", "term with an argument — { -term(param: \"x\") }", "head2head_format/rhoella_term-param", "head2head_format/fluent-rs_term-param", nil],
  ["cold start", "parse the file + format one message", "head2head_cold/rhoella", "head2head_cold/fluent-rs", nil],
].freeze

def median_ns(dir, started, baseline)
  path = File.join(ROOT, "target/criterion", dir, baseline, "estimates.json")
  abort "missing #{path} — run the bench without --parse-only first" unless File.file?(path)
  if started && File.mtime(path) < started - 1
    abort "#{path} is older than this run — the bench did not write it"
  end
  JSON.parse(File.read(path)).fetch("median").fetch("point_estimate")
end

# The harness's own throughput record for a row (criterion's benchmark.json):
# {"Bytes" => N} for the parse rows, {"Elements" => N} for format-all.
def throughput(dir, started, baseline)
  path = File.join(ROOT, "target/criterion", dir, baseline, "benchmark.json")
  abort "missing #{path} — run the bench without --parse-only first" unless File.file?(path)
  if started && File.mtime(path) < started - 1
    abort "#{path} is older than this run — the bench did not write it"
  end
  JSON.parse(File.read(path)).fetch("throughput")
end

# The scaling rows (benches/scaling.rs, rhoella-rs#176): [group, bench,
# rhoella dir, fluent-rs dir, messages]. The byte size of a parse row and
# the element count of the format-all row come from the harness's own
# throughput record (see above); `messages` is the row's label count.
SCALING_ROWS = [
  ["parse → bundle", "8 messages (282 B)",
   "scaling_parse/rhoella_bundle_small-8-messages", "scaling_parse/fluent-rs_bundle_small-8-messages", 8],
  ["parse → bundle", "200 messages (15.9 KB)",
   "scaling_parse/rhoella_bundle_large-200-messages", "scaling_parse/fluent-rs_bundle_large-200-messages", 200],
  ["parse → bundle", "2,000 messages (171 KB)",
   "scaling_parse/rhoella_bundle_large-2000-messages", "scaling_parse/fluent-rs_bundle_large-2000-messages", 2_000],
  ["parse → bundle", "20,000 messages (1.83 MB)",
   "scaling_parse/rhoella_bundle_large-20000-messages", "scaling_parse/fluent-rs_bundle_large-20000-messages", 20_000],
  ["format all messages", "200-message bundle (400 messages)",
   "scaling_format-all/rhoella_all-200-messages", "scaling_format-all/fluent-rs_all-200-messages", nil],
].freeze

# MB/s (10^6 bytes/s) from bytes per iteration and the median in ns.
def mbps(bytes, ns)
  (bytes.to_f / ns * 1000.0).round(1)
end

def fmt_ns(ns)
  if ns >= 1_000_000
    "#{(ns / 1_000_000.0).round(2)} ms"
  elsif ns >= 1_000
    us = ns / 1_000.0
    us >= 100 ? "#{us.round} µs" : "#{us.round(2)} µs"
  else
    "#{ns.round} ns"
  end
end

cargo = ["cargo", "bench", "--bench", "head2head", "--bench", "cold", "--bench", "scaling"]
if options[:quick]
  cargo += ["--", "--warm-up-time", "1", "--measurement-time", "3", "--sample-size", "20"]
end
command = cargo.join(" ")

load_before = load_average
threshold = options[:max_load] || (Etc.nprocessors / 2.0)
unless options[:parse_only] || options[:force]
  if load_before > threshold
    abort "refusing to measure: 1-minute load #{load_before} > #{threshold} " \
          "(#{Etc.nprocessors} cores; --max-load or --force overrides) — wait for a quiet host"
  end
end

started = nil
unless options[:parse_only]
  puts "# load #{load_before} (threshold #{threshold}) — running: #{command}"
  started = Time.now
  Dir.chdir(ROOT) { system(*cargo) || abort("cargo bench failed") }
end
load_after = load_average

cargo_toml = File.read(File.join(ROOT, "Cargo.toml"))
rhoella_version = cargo_toml[/^version\s*=\s*"([^"]+)"/, 1]
cargo_lock = File.read(File.join(ROOT, "Cargo.lock"))
fluent_version = cargo_lock[/name = "fluent"\nversion = "([^"]+)"/, 1]
rustc_version = `rustc --version`.split[1]
host = options[:host] || default_host
measured = Date.today.iso8601

ts_string = ->(s) { "'#{s.gsub("\\", "\\\\\\\\").gsub("'", "\\\\'")}'" }

if options[:scaling]
  scaling = SCALING_ROWS.map do |group, bench, rhoella_dir, fluent_dir, messages|
    rhoella_ns = median_ns(rhoella_dir, started, options[:baseline])
    fluent_ns = median_ns(fluent_dir, started, options[:baseline])
    tp = throughput(rhoella_dir, started, options[:baseline])
    fluent_tp = throughput(fluent_dir, started, options[:baseline])
    unless tp == fluent_tp
      abort "#{group} #{bench}: the rhoella and fluent-rs rows record different throughput (#{tp} vs #{fluent_tp})"
    end
    [group, bench, rhoella_ns, fluent_ns, rhoella_ns / fluent_ns, tp, messages]
  end
  lines = []
  lines << "# measured #{measured} — load 1m #{load_before} → #{load_after} (threshold #{threshold}, #{Etc.nprocessors} cores)"
  lines << "# ratios (rhoella / fluent-rs): " + scaling.map { |r| "#{r[4].round(2)}×" }.join(", ")
  lines << "export const SCALING = {"
  lines << "  measured: #{ts_string.call(measured)},"
  lines << "  host: #{ts_string.call(host)},"
  lines << "  rustc: #{ts_string.call(rustc_version)},"
  lines << "  rhoella: #{ts_string.call(rhoella_version)},"
  lines << "  fluentRs: #{ts_string.call(fluent_version)},"
  lines << "  command: #{ts_string.call(command)},"
  lines << "  harness: 'https://github.com/rhoella/rhoella-rs/blob/main/benches/scaling.rs',"
  lines << "  // Median of the criterion estimate. The parse rows build the bundle from a"
  lines << "  // growing corpus (the head2head generator: the large corpus repeats a"
  lines << "  // two-message unit; bytes is the exact .ftl source size, messages the row's"
  lines << "  // label count); MBps = bytes per median second (10^6 bytes/s). The"
  lines << "  // format-all row formats every message of the 200-message corpus per"
  lines << "  // iteration; per-message = median / messages."
  lines << "  rows: ["
  format_all = nil
  scaling.each do |group, bench, rhoella_ns, fluent_ns, ratio, tp, messages|
    ratio_s = ts_string.call("#{ratio.round(2)}×")
    if tp.key?("Bytes")
      bytes = tp["Bytes"]
      lines << "    { group: #{ts_string.call(group)}, bench: #{ts_string.call(bench)}, " \
               "messages: #{messages}, bytes: #{bytes}, " \
               "rhoella: #{ts_string.call(fmt_ns(rhoella_ns))}, fluent: #{ts_string.call(fmt_ns(fluent_ns))}, " \
               "ratio: #{ratio_s}, rhoellaMBps: #{mbps(bytes, rhoella_ns)}, fluentMBps: #{mbps(bytes, fluent_ns)} },"
    elsif tp.key?("Elements")
      elements = tp["Elements"]
      format_all = "  formatAll: { group: #{ts_string.call(group)}, bench: #{ts_string.call(bench)}, " \
                   "messages: #{elements}, " \
                   "rhoella: #{ts_string.call(fmt_ns(rhoella_ns))}, fluent: #{ts_string.call(fmt_ns(fluent_ns))}, " \
                   "ratio: #{ratio_s}, " \
                   "rhoellaPerMessage: #{ts_string.call(fmt_ns(rhoella_ns / elements))}, " \
                   "fluentPerMessage: #{ts_string.call(fmt_ns(fluent_ns / elements))} } as ScalingFormatAllRow,"
    else
      abort "#{group} #{bench}: unknown throughput record #{tp.inspect} (expected Bytes or Elements)"
    end
  end
  lines << "  ] as ScalingRow[],"
  abort "the scaling rows carry no format-all row (Elements throughput)" unless format_all
  lines << format_all
  lines << "}"
  block = lines.join("\n") + "\n"
else
  rows = ROWS.map do |group, bench, rhoella_dir, fluent_dir, note|
    rhoella_ns = median_ns(rhoella_dir, started, options[:baseline])
    fluent_ns = median_ns(fluent_dir, started, options[:baseline])
    ratio = rhoella_ns / fluent_ns
    [group, bench, rhoella_ns, fluent_ns, ratio, note]
  end
  lines = []
  lines << "# measured #{measured} — load 1m #{load_before} → #{load_after} (threshold #{threshold}, #{Etc.nprocessors} cores)"
  lines << "# ratios (rhoella / fluent-rs): " + rows.map { |_, _, _, _, ratio, _| "#{ratio.round(2)}×" }.join(", ")
  lines << "export const BENCHMARKS = {"
  lines << "  measured: #{ts_string.call(measured)},"
  lines << "  host: #{ts_string.call(host)},"
  lines << "  rustc: #{ts_string.call(rustc_version)},"
  lines << "  rhoella: #{ts_string.call(rhoella_version)},"
  lines << "  fluentRs: #{ts_string.call(fluent_version)},"
  lines << "  command: #{ts_string.call(command)},"
  lines << "  harness: 'https://github.com/rhoella/rhoella-rs/blob/main/benches/head2head.rs',"
  lines << "  // Median of the criterion estimate; \"parse → bundle\" builds the bundle"
  lines << "  // from the source the way a host does at start-up, \"format\" renders one"
  lines << "  // message from that bundle."
  lines << "  rows: ["
  rows.each do |group, bench, rhoella_ns, fluent_ns, _ratio, note|
    row = "    { group: #{ts_string.call(group)}, bench: #{ts_string.call(bench)}, " \
          "rhoella: #{ts_string.call(fmt_ns(rhoella_ns))}, fluent: #{ts_string.call(fmt_ns(fluent_ns))}"
    row += ", note: #{ts_string.call(note)}" if note
    lines << "#{row} },"
  end
  lines << "  ] as BenchmarkRow[],"
  lines << "}"
  block = lines.join("\n") + "\n"
end

if options[:out]
  File.write(options[:out], block)
  puts "# written to #{options[:out]}"
end
puts block
