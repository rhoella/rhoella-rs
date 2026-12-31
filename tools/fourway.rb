# frozen_string_literal: true

# The four-way benchmark board driver (rhoella-rs#124): runs the Rust
# runner (benches/fourway — rhoella, fluent-rs, ICU4X formatters) and
# the Node runner (benches/fourway/js — @fluent/bundle and
# intl-messageformat), merges the two JSON documents, enforces the
# identical-output precheck BEFORE anything is reported and prints the
# board as a markdown table. Exits 1 when two engines that render the
# same row disagree on its output, or when a row has fewer than two
# engines.
#
#   ruby tools/fourway.rb                 # build (cargo) + run both runners
#   ruby tools/fourway.rb --skip-build    # reuse the built Rust runner
#   node benches/fourway/js/fourway.mjs   # (the JS legs need npm ci --prefix benches/fourway/js)
#
# The timing rows are recorded, never gated on machine noise; the
# bar for rhoella ≤ fluent-rs lives in the head-to-head bench gate
# (tools/bench_refresh.rb --check in bench.yml).

require "json"
require "optparse"

ROOT = File.expand_path("..", __dir__)

options = { skip_build: false, rust_json: nil, js_json: nil, out: nil, check_primitives: false }
OptionParser.new do |opts|
  opts.banner = "Usage: ruby tools/fourway.rb [options]"
  opts.on("--skip-build", "do not run cargo build first") { options[:skip_build] = true }
  opts.on("--rust-json FILE", "read the Rust runner's JSON from FILE instead of running it") { |v| options[:rust_json] = v }
  opts.on("--js-json FILE", "read the Node runner's JSON from FILE instead of running it") { |v| options[:js_json] = v }
  opts.on("--out FILE", "write the merged board as JSON to FILE") { |v| options[:out] = v }
  opts.on("--check-primitives", "fail when rhoella / ICU4X exceeds a bar on a primitive row (rhoella-rs#143)") { options[:check_primitives] = true }
end.parse!

ENGINES = %w[rhoella fluent-rs icu4x fluent-js intl-messageformat formatjs-icu formatjs-intl messageformat].freeze
ENGINE_LABELS = {
  "rhoella" => "rhoella",
  "fluent-rs" => "fluent-rs",
  "icu4x" => "ICU4X",
  "fluent-js" => "fluent.js",
  "intl-messageformat" => "intl-messageformat",
  "formatjs-icu" => "FormatJS ICU (Rust)",
  "formatjs-intl" => "FormatJS Intl (Rust)",
  "messageformat" => "messageformat 4 (MF2)",
}.freeze

def run_rust(options)
  return JSON.parse(File.read(options[:rust_json])) if options[:rust_json]

  manifest = File.join(ROOT, "benches/fourway/Cargo.toml")
  Dir.chdir(ROOT) do
    unless options[:skip_build]
      system("cargo", "build", "--release", "--manifest-path", manifest) || abort("cargo build failed")
    end
    args = ["cargo", "run", "--release", "--quiet", "--manifest-path", manifest]
    args += ["--", "--check-primitives"] if options[:check_primitives]
    out = IO.popen(args, &:read)
    abort("the Rust four-way runner failed") unless $?.success?
    JSON.parse(out)
  end
end

def run_js(options)
  return JSON.parse(File.read(options[:js_json])) if options[:js_json]

  Dir.chdir(ROOT) do
    out = IO.popen(["node", "benches/fourway/js/fourway.mjs"], &:read)
    unless $?.success?
      abort("the JS four-way runner failed — install its dependencies with: " \
            "npm ci --prefix benches/fourway/js\n#{out}")
    end
    JSON.parse(out)
  end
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

rust = run_rust(options)
js = run_js(options)

rows = {}
label_by_row = {}
[rust, js].each do |document|
  document.fetch("rows").each do |entry|
    id = entry.fetch("row")
    label_by_row[id] ||= entry.fetch("label")
    rows[id] ||= {}
    entry.fetch("results").each do |engine, result|
      rows[id][engine] = result
    end
  end
end
order = []
[rust, js].each do |document|
  document.fetch("rows").each { |entry| order << entry.fetch("row") unless order.include?(entry.fetch("row")) }
end

mismatches = []
short_rows = []
order.each do |id|
  by_engine = rows.fetch(id)
  short_rows << id if by_engine.size < 2
  outputs = by_engine.transform_values { |result| result.fetch("output") }
  uniq = outputs.values.uniq
  mismatches << [id, outputs] if uniq.size > 1
end

if !mismatches.empty?
  mismatches.each do |id, outputs|
    warn "identical-output check FAILED for #{id}:"
    outputs.each { |engine, output| warn "  #{engine}: #{output.inspect}" }
  end
  abort("the four-way board refuses a row whose engines disagree")
end
unless short_rows.empty?
  abort("rows with fewer than two engines: #{short_rows.join(', ')}")
end

merged = {
  "generated" => Time.now.utc.strftime("%Y-%m-%dT%H:%M:%SZ"),
  "engines" => ENGINES.select { |engine| rows.values.any? { |by_engine| by_engine.key?(engine) } },
  "rows" => order.map { |id| { "row" => id, "label" => label_by_row.fetch(id), "results" => rows.fetch(id) } },
}
File.write(options[:out], JSON.pretty_generate(merged) + "\n") if options[:out]

puts "| Row | #{ENGINES.map { |engine| ENGINE_LABELS.fetch(engine) }.join(' | ')} |"
puts "|---|#{ENGINES.map { '---:' }.join('|')}|"
order.each do |id|
  by_engine = rows.fetch(id)
  cells = ENGINES.map do |engine|
    result = by_engine[engine]
    next "—" if result.nil?

    cell = fmt_ns(result.fetch("ns"))
    if engine != "rhoella" && by_engine["rhoella"]
      ratio = result.fetch("ns") / by_engine["rhoella"].fetch("ns")
      cell += " (#{ratio.round(2)}×)"
    end
    cell
  end
  puts "| #{label_by_row.fetch(id)} | #{cells.join(' | ')} |"
end

puts
puts "x× = that engine's time / rhoella's time (below 1.00 is faster than rhoella); — = row not applicable"
puts "identical-output precheck: all #{order.size} rows agree across " \
     "#{merged['engines'].size} engines (#{merged['engines'].join(', ')})"
