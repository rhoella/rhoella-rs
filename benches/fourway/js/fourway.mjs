// The JS legs of the four-way benchmark board (rhoella-rs#124):
// fluent.js (@fluent/bundle) on the same FTL sources as the Rust
// engines, FormatJS intl-messageformat (ICU MessageFormat 1) on the
// ICU MF1 equivalents of the messages those syntaxes share, and the
// `messageformat` 4.x polyfill (Unicode MessageFormat 2, LDML 48.2)
// on the MF2 equivalents (rhoella-rs#146).
//
// Prints one JSON document; tools/fourway.rb merges it with the Rust
// runner's document, checks the identical-output precheck across
// engines and renders the board.
//
//   node benches/fourway/js/fourway.mjs

import { FluentBundle, FluentResource } from '@fluent/bundle'
import IntlMessageFormat from 'intl-messageformat'
import { MessageFormat } from 'messageformat'
import { DraftFunctions } from 'messageformat/functions'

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

// The MessageFormat 2 equivalents (the `messageformat` 4.x polyfill
// implements MF2, not MF1/Fluent: the same rows expressed in MF2
// syntax), with bidi isolation off — the convention the other engines
// measure under — and the draft function registry for :number.
const MF2_OPTS = { bidiIsolation: 'none', functions: DraftFunctions }
const MF2 = {
  greeting: 'Hello, {$who}!',
  pick: '.input {$count :number}\n.match $count\none {{One item}}\n* {{{$count} items}}',
}
const MF2_ARGS = { who: 'rhoella', count: 7 }
const mf2Greeting = new MessageFormat('en-US', MF2.greeting, MF2_OPTS)
const mf2Pick = new MessageFormat('en-US', MF2.pick, MF2_OPTS)
const mf2Annex = new MessageFormat('en-US', 'The annex of 0.', MF2_OPTS)
const MF2_SMALL = [
  'Hello, {$who}!',
  'Goodbye, {$who}.',
  'Version {$version} signed off.',
  'A term',
  'A term in text',
  'x in text',
  MF2.pick,
  'You have {$count :number} items.',
]
function mf2Large(messages) {
  const out = []
  for (let i = 0; i < messages; i++) {
    out.push(i === 1 ? 'The annex of 0.' : `Message ${i} with plain text and ${i}.`)
  }
  return out
}
const MF2_LARGE = mf2Large(LARGE_MESSAGES)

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
  // at formatter construction, which is its cold-start row;
  // messageformat parses one MF2 message per MessageFormat constructor —
  // it is measured on its own with fewer iterations because its MF2
  // parser is ~100 µs per message, and the rows merge by id in
  // tools/fourway.rb).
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
    measureRow('parse_bundle_small', 'parse → bundle — 8 messages (282 B)', 20, 10, [
      {
        engine: 'messageformat',
        output: mf2Greeting.format(MF2_ARGS),
        run() {
          for (const src of MF2_SMALL) new MessageFormat('en-US', src, MF2_OPTS)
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
  rows.push(
    measureRow('parse_bundle_large', 'parse → bundle — 200 messages (15.9 KB)', 1, 6, [
      {
        engine: 'messageformat',
        output: mf2Annex.format({}),
        run() {
          for (const src of MF2_LARGE) new MessageFormat('en-US', src, MF2_OPTS)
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
      entries.push({
        engine: 'messageformat',
        output: mf2Greeting.format(MF2_ARGS),
        run() {
          mf2Greeting.format(MF2_ARGS)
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

  // messageformat's :number function builds an Intl.NumberFormat per
  // call (~70 µs), two orders of magnitude above the other engines'
  // plural rows — measured on its own with a smaller batch so the job
  // stays fast (the row merges by id in tools/fourway.rb).
  rows.push(
    measureRow('format_select', 'format — plural select', 50, 10, [
      {
        engine: 'messageformat',
        output: mf2Pick.format(MF2_ARGS),
        run() {
          mf2Pick.format(MF2_ARGS)
        },
      },
    ]),
  )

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
      {
        engine: 'messageformat',
        output: mf2Greeting.format(MF2_ARGS),
        run() {
          const mf = new MessageFormat('en-US', MF2.greeting, MF2_OPTS)
          mf.format(MF2_ARGS)
        },
      },
    ]),
  )

  const document = {
    runner: 'js',
    engines: ['fluent-js', 'intl-messageformat', 'messageformat'],
    node: process.version,
    rows,
  }
  process.stdout.write(JSON.stringify(document, null, 2) + '\n')
}

main()
