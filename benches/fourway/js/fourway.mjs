// The JS legs of the four-way benchmark board (rhoella-rs#124):
// fluent.js (@fluent/bundle) on the same FTL sources as the Rust
// engines, and FormatJS intl-messageformat (ICU MessageFormat 1) on
// the ICU MF1 equivalents of the messages those syntaxes share.
//
// Prints one JSON document; tools/fourway.rb merges it with the Rust
// runner's document, checks the identical-output precheck across
// engines and renders the board.
//
//   node benches/fourway/js/fourway.mjs

import { FluentBundle, FluentResource } from '@fluent/bundle'
import IntlMessageFormat from 'intl-messageformat'

const SMALL_SOURCE = `
greeting = Hello, { $who }!
farewell = Goodbye, { $who }.
signed-off = Version { $version } signed off.
.term = A term
-term = A term
uses-term = { -term } in text
uses-term-param = { -term(param: "x") } in text
pick = { $count ->
    [one] One item
   *[other] { $count } items
}
`

const LARGE_MESSAGES = 200

function largeSource(messages) {
  let out = ''
  for (let i = 0; i < messages; i++) {
    out += `msg${i} = Message ${i} with { $arg${i} } and { msg${i}a }.\nmsg${i}a = The annex of ${i}.\n`
  }
  return out
}

const FLUENT_ARGS = { who: 'rhoella', version: '1.5', count: 7 }

function fluentBundle(source) {
  const bundle = new FluentBundle('en-US', { useIsolating: false })
  const errors = bundle.addResource(new FluentResource(source))
  if (errors.length > 0) {
    throw new Error(`fluent.js rejected the source: ${errors[0]}`)
  }
  return bundle
}

// The shared corpus (kept in sync with benches/fourway/src/main.rs)
// defines `-term = A term`, so the term rows resolve cleanly; the
// errors array is still passed (fluent.js throws on a resolution error
// unless one is given) and stays empty.
function fluentFormat(bundle, id, errors = []) {
  return bundle.formatPattern(bundle.getMessage(id).value, FLUENT_ARGS, errors)
}

// The ICU MessageFormat 1 equivalents (intl-messageformat implements
// MF1, not Fluent: only the rows expressible in both syntaxes).
const MF1 = {
  greeting: new IntlMessageFormat('Hello, {who}!', 'en-US'),
  pick: new IntlMessageFormat('{count, plural, one {One item} other {{count} items}}', 'en-US'),
}

const MF1_ARGS = { who: 'rhoella', count: 7 }

const nowNs = () => process.hrtime.bigint()

function measureRow(row, label, iters, rounds, entries) {
  for (const entry of entries) {
    for (let i = 0; i < Math.min(iters, 200); i++) entry.run()
  }
  const n = entries.length
  const best = new Array(n).fill(Infinity)
  for (let round = 0; round < rounds; round++) {
    for (let k = 0; k < n; k++) {
      const index = (k + round) % n
      const entry = entries[index]
      const start = nowNs()
      for (let i = 0; i < iters; i++) entry.run()
      const ns = Number(nowNs() - start) / iters
      if (ns < best[index]) best[index] = ns
    }
  }
  const results = {}
  for (let i = 0; i < n; i++) {
    results[entries[i].engine] = { engine: entries[i].engine, ns: best[i], output: entries[i].output }
  }
  return { row, label, results }
}

function main() {
  const rows = []
  const large = largeSource(LARGE_MESSAGES)

  // parse → bundle (fluent.js; intl-messageformat parses per message
  // at formatter construction, which is its cold-start row).
  rows.push(
    measureRow('parse_bundle_small', 'parse → bundle — 8 messages (282 B)', 300, 15, [
      {
        engine: 'fluent-js',
        output: fluentFormat(fluentBundle(SMALL_SOURCE), 'greeting'),
        run() {
          const bundle = fluentBundle(SMALL_SOURCE)
          bundle.getMessage('greeting')
        },
      },
    ]),
  )

  rows.push(
    measureRow('parse_bundle_large', 'parse → bundle — 200 messages (15.9 KB)', 30, 12, [
      {
        engine: 'fluent-js',
        output: fluentFormat(fluentBundle(large), 'msg0a'),
        run() {
          const bundle = fluentBundle(large)
          bundle.getMessage('msg0a')
        },
      },
    ]),
  )

  const bundle = fluentBundle(SMALL_SOURCE)

  for (const [row, label, id] of [
    ['format_variables', 'format — variables: Hello, { $who }!', 'greeting'],
    ['format_select', 'format — plural select', 'pick'],
    ['format_term', 'format — term reference: { -term }', 'uses-term'],
    ['format_term_param', 'format — term with an argument: { -term(param: "x") }', 'uses-term-param'],
  ]) {
    const pattern = bundle.getMessage(id).value
    const errors = []
    const entries = [
      {
        engine: 'fluent-js',
        output: fluentFormat(bundle, id),
        run() {
          bundle.formatPattern(pattern, FLUENT_ARGS, errors)
          errors.length = 0
        },
      },
    ]
    if (id === 'greeting') {
      entries.push({
        engine: 'intl-messageformat',
        output: MF1.greeting.format(MF1_ARGS),
        run() {
          MF1.greeting.format(MF1_ARGS)
        },
      })
    }
    if (id === 'pick') {
      entries.push({
        engine: 'intl-messageformat',
        output: MF1.pick.format(MF1_ARGS),
        run() {
          MF1.pick.format(MF1_ARGS)
        },
      })
    }
    rows.push(measureRow(row, label, 10000, 15, entries))
  }

  // Cold start: build the bundle (fluent.js) / construct the
  // formatter (intl-messageformat) and render one message.
  rows.push(
    measureRow('cold_start', 'cold start — parse the file + format one message', 300, 15, [
      {
        engine: 'fluent-js',
        output: fluentFormat(fluentBundle(SMALL_SOURCE), 'greeting'),
        run() {
          const b = fluentBundle(SMALL_SOURCE)
          fluentFormat(b, 'greeting')
        },
      },
      {
        engine: 'intl-messageformat',
        output: MF1.greeting.format(MF1_ARGS),
        run() {
          const formatter = new IntlMessageFormat('Hello, {who}!', 'en-US')
          formatter.format(MF1_ARGS)
        },
      },
    ]),
  )

  const document = {
    runner: 'js',
    engines: ['fluent-js', 'intl-messageformat'],
    node: process.version,
    rows,
  }
  process.stdout.write(JSON.stringify(document, null, 2) + '\n')
}

main()
