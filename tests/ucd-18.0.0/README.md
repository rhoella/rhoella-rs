# UCD 18.0.0 default break tests

The Unicode Character Database's own default break tests, vendored for the
break-DFA parity tests (`src/break_dfa.rs`): the DFA fast path must reproduce
the same boundaries as the rule engine and match the UCD expectations.

| file | cases | sha256 |
|---|---:|---|
| `GraphemeBreakTest.txt` | 853 | `b0cf047ee94485bbdc846de2b902f5f8a815f6b674f9d04223cddadd91c9df31` |
| `WordBreakTest.txt` | 1,944 | `3dd70c071781276067c680d87303f60434adce7b067bd063194af374edad86a5` |
| `SentenceBreakTest.txt` | 512 | `84ca7516e7bd1203ab7e8d888ae77f0a0af0a254d10e09a2847000588848885c` |
| `LineBreakTest.txt` | 19,346 | `fd9ff9eca411080085b41471bba79ae19d9db2e16924f9770b8509f1affd3f95` |

Source: `https://www.unicode.org/Public/18.0.0/ucd/auxiliary/`
(the same files and pins as the reference's `tools/line_break_gate.rb`).
Unicode License v3 — see <https://www.unicode.org/license.txt>.
