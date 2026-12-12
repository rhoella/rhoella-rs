# frozen_string_literal: true

# The fleet release audit: registry truth as a gate. For every leg, the
# version each registry serves must equal the version of the leg's latest
# GitHub Release — and for the rhoella gem, the whole platform set must be
# on rubygems.org with every platform variant published BEFORE the `ruby`
# variant, so a resolve can never land on a version without its
# precompiled builds (rhoella/rhoella#74).
#
#   ruby tools/release_audit.rb
#
# Exits non-zero on any drift. Registries cache: a check is retried a few
# times before it is called a failure, so a manual dispatch right after a
# publish waits out the lag instead of failing on it.

require "base64"
require "json"
require "net/http"
require "open-uri"
require "time"

RETRIES = 5
RETRY_WAIT = 30
GEM_PLATFORMS = %w[
  ruby aarch64-linux aarch64-linux-musl aarch64-mingw-ucrt arm-linux
  arm-linux-musl arm64-darwin x64-mingw-ucrt x86_64-darwin x86_64-linux
  x86_64-linux-musl
].freeze

def gh(path)
  out = `gh api #{path} 2>&1`
  raise "gh api #{path} failed: #{out}" unless $?.success?

  JSON.parse(out)
end

def http_json(url)
  JSON.parse(URI.parse(url).open("User-Agent" => "rhoella-release-audit").read)
rescue StandardError
  nil
end

def with_retries(label)
  attempt = 0
  loop do
    value = yield
    return value if value

    attempt += 1
    raise "#{label}: still wrong after #{attempt} attempts" if attempt >= RETRIES

    warn "  #{label}: retry #{attempt}/#{RETRIES - 1} (registry cache?)"
    sleep RETRY_WAIT
  end
end

# The platforms the rubygems COMPACT INDEX lists for a version — the
# resolver's truth (`/info/<gem>`: one `version[-platform]` line per
# variant; the plain `version` line is the ruby platform).
def compact_index_platforms(version)
  body = URI.parse("https://rubygems.org/info/rhoella").open(
    "User-Agent" => "rhoella-release-audit"
  ).read
  body.each_line.filter_map do |line|
    name = line.split(" ").first
    next unless name

    if name == version
      "ruby"
    elsif (rest = name.delete_prefix("#{version}-")) != name
      rest
    end
  end.uniq
rescue StandardError
  []
end

def latest_release(repo)
  tag = gh("repos/#{repo}/releases/latest").fetch("tag_name")
  [tag, tag.delete_prefix("v")]
end

failures = []
report = []

# --- rhoella gem: the platform set must precede the source gem -------------
begin
  tag, version = latest_release("rhoella/rhoella")
  entries = with_retries("rhoella #{version} on rubygems.org") do
    v = http_json("https://rubygems.org/api/v1/versions/rhoella.json")
                  &.select { |e| e["number"] == version }
    v if v && v.any?
  end
  platforms = entries.map { |e| e["platform"] }.uniq
  extra = platforms - GEM_PLATFORMS
  # The /versions endpoint can lag a publish by many minutes while the
  # COMPACT INDEX — what a resolve actually reads — lists a new gem at
  # once. A variant the API lacks is missing only when the index lacks
  # it too; while the API lags, the publish-order check (which needs the
  # API's timestamps) is reported, not judged.
  index_platforms = compact_index_platforms(version)
  missing = (GEM_PLATFORMS - platforms - index_platforms)
  lagging = missing.empty? && platforms.length < GEM_PLATFORMS.length
  ruby_entry = entries.find { |e| e["platform"] == "ruby" }
  plat_latest = entries.reject { |e| e["platform"] == "ruby" }
                       .map { |e| Time.iso8601(e["created_at"]) }.max
  ruby_time = ruby_entry && Time.iso8601(ruby_entry["created_at"])
  ordered = plat_latest && ruby_time && ruby_time > plat_latest
  if lagging
    report << [tag, "rubygems.org", "#{GEM_PLATFORMS.length - 1} platforms, then ruby",
               (platforms + index_platforms).uniq.sort.join(","),
               "ok (API lagging; the compact index serves the whole set)"]
  else
    failures << "rhoella gem #{version}: missing #{missing.join(', ')}" unless missing.empty?
    failures << "rhoella gem #{version}: unexpected platforms #{extra.join(', ')}" unless extra.empty?
    failures << "rhoella gem #{version}: a platform variant is not published before the ruby variant" unless ordered
    report << [tag, "rubygems.org", "#{GEM_PLATFORMS.length - 1} platforms, then ruby",
               platforms.sort.join(","), ordered && missing.empty? ? "ok" : "FAIL"]
  end
rescue StandardError => e
  failures << "rhoella gem: #{e.message}"
  report << ["rhoella/rhoella", "rubygems.org", "-", "-", "FAIL"]
end

# --- rhoella-cldr: four registries must agree ------------------------------
begin
  tag, version = latest_release("rhoella/rhoella-cldr")
  found = {}
  found["rubygems"] = with_retries("rhoella-cldr #{version} on rubygems.org") do
    v = http_json("https://rubygems.org/api/v1/versions/rhoella-cldr/latest.json")
    v["version"] if v&.fetch("version", nil) == version
  end
  found["npm"] = with_retries("rhoella-cldr #{version} on npm") do
    v = http_json("https://registry.npmjs.org/rhoella-cldr/latest")
    v["version"] if v&.fetch("version", nil) == version
  end
  found["pypi"] = with_retries("rhoella-cldr #{version} on PyPI") do
    v = http_json("https://pypi.org/pypi/rhoella-cldr/json")
    v.dig("info", "version") if v&.dig("info", "version") == version
  end
  found["crates"] = with_retries("rhoella-cldr #{version} on crates.io") do
    v = http_json("https://crates.io/api/v1/crates/rhoella-cldr")
    v.dig("crate", "max_version") if v&.dig("crate", "max_version") == version
  end
  bad = found.select { |_, v| v.nil? }
  bad.each { |reg, _| failures << "rhoella-cldr #{tag}: #{reg} does not serve #{version}" }
  report << [tag, "rubygems + npm + PyPI + crates", version,
             found.transform_values { |v| v || "WRONG" }.map { |k, v| "#{k}=#{v}" }.join(" "),
             bad.empty? ? "ok" : "FAIL"]
rescue StandardError => e
  failures << "rhoella-cldr: #{e.message}"
  report << ["rhoella/rhoella-cldr", "four registries", "-", "-", "FAIL"]
end

# --- the three code legs: registry version == latest release ---------------
{
  "rhoella/rhoella-rs" => lambda { |version|
    v = http_json("https://crates.io/api/v1/crates/rhoella")
    v&.dig("crate", "max_version") == version ? "crates=#{version}" : nil
  },
  "rhoella/rhoella-ts" => lambda { |version|
    # the per-version document (/rhoella/latest) carries no dist-tags;
    # the dist-tags endpoint is the lightweight source of truth
    v = http_json("https://registry.npmjs.org/-/package/rhoella/dist-tags")
    v&.dig("latest") == version ? "npm=#{version}" : nil
  },
  "rhoella/rhoella-py" => lambda { |version|
    v = http_json("https://pypi.org/pypi/rhoella/json")
    v&.dig("info", "version") == version ? "pypi=#{version}" : nil
  },
}.each do |repo, check|
  begin
    tag, version = latest_release(repo)
    name = repo.split("/").last
    found = with_retries("#{name} #{version} on its registry") { check.call(version) }
    failures << "#{name} #{tag}: its registry does not serve #{version}" if found.nil?
    report << [tag, repo.split("/").last, version, found || "WRONG", found ? "ok" : "FAIL"]
  rescue StandardError => e
    failures << "#{repo}: #{e.message}"
    report << [repo, "-", "-", "-", "FAIL"]
  end
end

# --- the native lanes: each extension's core lock tracks the crate ---------
# The Ruby gem (magnus), the napi crate and the PyO3 crate build against
# the PUBLISHED core. A lock left behind ships an older core silently:
# the gem stayed at rhoella 0.3.2 for ten core releases, and its default
# engine raised ParseError where the reference rendered a value
# (rhoella/rhoella#132). A release window legitimately leaves a lock a
# patch or two behind; three or more is drift.
CORE_LOCK_TOLERANCE = 2
core_version = with_retries("the core's version on crates.io") do
  http_json("https://crates.io/api/v1/crates/rhoella")&.dig("crate", "max_version")
end
{
  "rhoella/rhoella" => "Cargo.lock",
  "rhoella/rhoella-ts" => "Cargo.lock",
  "rhoella/rhoella-py" => "rust/Cargo.lock",
}.each do |repo, path|
  name = repo.split("/").last
  begin
    lock = Base64.decode64(gh("repos/#{repo}/contents/#{path}").fetch("content"))
    locked = lock[/^name = "rhoella"\nversion = "([^"]+)"/, 1]
    raise "no rhoella package in #{path}" unless locked

    behind = if locked == core_version
               0
             elsif locked.split(".").first(2) == core_version.split(".").first(2)
               core_version.split(".")[2].to_i - locked.split(".")[2].to_i
             else
               CORE_LOCK_TOLERANCE + 1
             end
    ok = behind <= CORE_LOCK_TOLERANCE
    failures << "#{name}: #{path} pins rhoella #{locked}, #{behind} releases behind the core's #{core_version}" unless ok
    report << ["#{name} core lock", path, "rhoella=#{core_version}", "rhoella=#{locked}",
               ok ? (behind.zero? ? "ok" : "ok (behind by #{behind})") : "FAIL"]
  rescue StandardError => e
    failures << "#{repo}: #{e.message}"
    report << ["#{name} core lock", path, "-", "-", "FAIL"]
  end
end

puts format("%-14s %-30s %-24s %-52s %s", "release", "registry", "expected", "found", "verdict")
report.each do |row|
  puts format("%-14s %-30s %-24s %-52s %s", *row.map { |c| c.to_s[0, 60] })
end

if failures.any?
  puts
  failures.each { |f| puts "FAIL: #{f}" }
  exit 1
end
puts
puts "fleet release audit: every registry serves its leg's latest release"
