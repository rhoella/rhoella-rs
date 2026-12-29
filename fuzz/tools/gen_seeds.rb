# frozen_string_literal: true

# Generates the cargo-fuzz seed corpora under fuzz/corpus/<target>/
# (rhoella/rhoella-rs#120) from the vendored fixtures:
#
# - fluent_bundle: the upstream parser fixtures (.ftl), the semantics
#   resources, the generated fuzz corpus (tests/fuzz-corpus.json) and a
#   few sources with NUL-separated `name=value` arguments.
# - mf2: the official MessageFormat 2 suite sources (testsuite/mf2/) and
#   the version-2 oracle sources, with the oracle's params encoded as
#   NUL-separated `name=value` pairs (`n:` number, `b:` boolean).
# - cst: the CST oracle's sources (fixtures + stream cases).
# - collation: a small hand-written set of strings and option objects.
# - rbnf: `<number>\0<locale>\0<ruleset>` triples.
#
# The corpus is committed (cargo-fuzz reads fuzz/corpus/<target> as its
# seed corpus); re-run after a testsuite or oracle update:
#
#   ruby fuzz/tools/gen_seeds.rb

require "json"
require "fileutils"

ROOT = File.expand_path("../..", __dir__)
CORPUS = File.join(ROOT, "fuzz", "corpus")

def write_seed(target, name, content)
  dir = File.join(CORPUS, target)
  FileUtils.mkdir_p(dir)
  File.binwrite(File.join(dir, name), content)
end

def slot(name)
  name.to_s.gsub(/[^A-Za-z0-9_.-]/, "_")
end

def mf2_param_seed(source, params)
  return source if params.nil? || params.empty?

  pairs = params.first(8).map do |name, value|
    encoded = case value
              when Float, Integer then "n:#{value}"
              when true, false then "b:#{value}"
              else value.to_s
              end
    "#{name}=#{encoded}"
  end
  "#{source}\0#{pairs.join("\0")}"
end

# ---- fluent_bundle ---------------------------------------------------------
Dir.glob(File.join(ROOT, "testsuite/upstream/fixtures/*.ftl")).sort.each do |path|
  write_seed("fluent_bundle", "upstream_#{slot(File.basename(path, ".ftl"))}", File.binread(path))
end
Dir.glob(File.join(ROOT, "testsuite/semantics/resources/*.ftl")).sort.each do |path|
  write_seed("fluent_bundle", "semantics_#{slot(File.basename(path, ".ftl"))}", File.binread(path))
end
fuzz_corpus = JSON.parse(File.read(File.join(ROOT, "tests/fuzz-corpus.json")))
fuzz_corpus["cases"].each_with_index do |c, i|
  write_seed("fluent_bundle", format("fuzz_corpus_%03d", i), c["source"])
end

ARG_SOURCES = [
  "hello = Hello, { $name }!\n",
  "n = { $n }\n",
  "items = { $count } items for { $name }\n    .attr = { $name }\n",
  "-brand = Rhoella\nmsg = { -brand } { NUMBER($n) } { -term }\n-term = term { $x }\n",
].freeze
ARG_VALUES = [
  "name=World\0count=3\0n=1.5",
  "name=\0n=0",
  "count=2\0name=Ada\0x=<b>",
  "n=1234567.25\0x=1",
].freeze
ARG_SOURCES.each_with_index do |source, i|
  write_seed("fluent_bundle", format("args_%02d", i), "#{source}\0#{ARG_VALUES[i % ARG_VALUES.size]}")
end

# ---- mf2 -------------------------------------------------------------------
Dir.glob(File.join(ROOT, "testsuite/mf2/*.json")).sort.each do |path|
  suite = JSON.parse(File.read(path))
  base = slot(File.basename(path, ".json"))
  (suite["tests"] || []).each_with_index do |t, i|
    src = t["src"] || t["source"]
    next unless src.is_a?(String)

    write_seed("mf2", format("suite_%s_%03d", base, i), src)
  end
end
mf2_oracle = JSON.parse(File.read(File.join(ROOT, "tests/mf2-oracle.json")))
mf2_oracle["cases"].each_with_index do |c, i|
  source = c["source"]
  next unless source.is_a?(String)

  write_seed("mf2", format("oracle_%03d", i), source)
  unless c["params"].nil? || c["params"].empty?
    write_seed("mf2", format("oracle_params_%03d", i), mf2_param_seed(source, c["params"]))
  end
end

# ---- cst -------------------------------------------------------------------
cst_oracle = JSON.parse(File.read(File.join(ROOT, "tests/cst-oracle.json")))
cst_oracle["fixtures"].each_with_index do |f, i|
  write_seed("cst", format("fixture_%03d_%s", i, slot(f["name"])), f["source"])
end
(cst_oracle["stream"] || []).each_with_index do |s, i|
  write_seed("cst", format("stream_%03d_%s", i, slot(s["name"])), s["source"])
end

# ---- collation -------------------------------------------------------------
COLLATION_SEEDS = [
  "a", "A", "\u00e4", "\u00c4", "\u00df", "ss", "stra\u00dfe", "STRASSE",
  "\u01c5", "\ufb01", "fi", "e\u0301", "\u00e9", "\u00c9",
  "\u3042", "\u30a2", "\uac00", "\ud55c", "\u4e2d", "\u4e2d\u6587",
  "\u{1F600}", "\u0627", "\u0628", "\u0410", "\u0430",
  "0", "10", "2", "01", "002", "a-b", "ab", "a b", "a\u00a0b",
  "a\0b",
  "a\0A\0{\"strength\":\"primary\"}",
  "stra\u00dfe\0strasse\0{\"case_first\":\"upper\"}",
  "10\0 2\0{\"numeric\":true}",
  "ab\0b\0{\"ignore_punctuation\":true}",
  "a\0b\0{\"strength\":\"secondary\",\"case_level\":true}",
  "\u00e4\0a\0{\"strength\":\"primary\"}",
].freeze
COLLATION_SEEDS.each_with_index do |seed, i|
  write_seed("collation", format("seed_%02d", i), seed)
end

# ---- rbnf ------------------------------------------------------------------
RBNF_SEEDS = [
  "0\0en\0spellout-cardinal", "42\0en\0spellout-cardinal",
  "1\0en\0spellout-ordinal", "21\0en\0spellout-ordinal",
  "1.5\0en\0spellout-cardinal", "-7\0en\0spellout-cardinal",
  "1000000\0en\0spellout-cardinal", "42\0ja\0spellout-cardinal",
  "42\0de\0spellout-cardinal-feminine", "42\0ru\0spellout-cardinal",
  "42\0ar\0spellout-cardinal", "42\0fr\0spellout-cardinal",
  "42\0es\0spellout-cardinal", "42\0zh\0spellout-cardinal",
  "1.25\0en\0spellout-ordinal", "123456789\0en\0spellout-cardinal",
  "nope\0en\0spellout-cardinal", "42\0xx\0spellout-cardinal",
  "42\0en\0no-such",
].freeze
RBNF_SEEDS.each_with_index do |seed, i|
  write_seed("rbnf", format("seed_%02d", i), seed)
end

%w[fluent_bundle mf2 cst collation rbnf].each do |target|
  count = Dir.glob(File.join(CORPUS, target, "*")).length
  warn "#{target}: #{count} seeds"
end
