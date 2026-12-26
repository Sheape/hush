# Writing a harness adapter

Read `crates/hush-harness/src/{lib,session,process,testing}.rs` first. They are the interface; this page only says how
adapters are built so that all of them look alike.

## Shape

`src/adapters/<name>/` holds:

| File | Contents |
|---|---|
| `mod.rs` | The `Harness` impl: capabilities, `probe`, `limits`, command line, and the session task that joins process and channels. |
| `decode.rs` | `struct Decoder` with `fn decode(&mut self, line: &Value) -> Vec<Event>` (or similar). Pure: no I/O, clock or randomness. |
| `tests.rs` | Fixture replays, plus `#[ignore]`d live tests. |

A harness with one module's worth of code may use fewer files. Add the module and its entry in `all()` to
`adapters/mod.rs`, keeping the order of `HarnessKind::ALL`.

## Rules

- The rules at the top of `lib.rs` are not negotiable, above all: only the vendor's program, only documented interfaces,
  no credentials, honest identity.
- Decode with small `#[derive(Deserialize)]` structs or `Value` access, whichever is shorter. Never fail on an unknown
  or missing field.
- When a turn ends for any reason, including a crash, close what is open: running tools become `Cancelled`, streaming
  items stop, requests close. Do it in one place.
- `Interrupt` always produces `TurnEnded(Interrupted)`. If the harness has not confirmed within 10 s, end its process
  and report `TurnEnded` then `Closed`.
- Usage keys are stable and values absolute. If the harness reports cumulative totals, subtract inside the adapter, per
  model, and handle a resumed session whose totals do not start at zero.
- `cost` is only what the harness reported. hush prices the rest elsewhere.
- Map `Permission` to the harness's own modes. If a harness cannot honour one, say so through `Capabilities` and a
  `Notice`; never run with more freedom than was asked for.
- Titles are one line and useful: the command, the path relative to `cwd`, the query. Use `prompt::one_line`.
- A comment explains why, not what. Say it once.

## Tests

Integration and property tests only. No small unit tests that restate the code.

1. Every fixture replays through the decoder, passes `check_contract`, and the interesting ones assert exact text, tool
   titles and statuses, usage totals and outcome.
2. Property tests (`proptest`) for what fixtures cannot enumerate: a recording that is truncated at any line, has unknown
   messages inserted or fields removed never panics and still keeps the contract once the session closes; usage adds up
   whatever way the same totals are split across turns and resumes.
3. A session against a fake harness (a small script written by the test) for behaviour over time: interrupt with no
   reply, crash mid-turn, answering a request, resuming, and that the arguments received match what was launched
   (model, effort, permission, MCP servers, instructions).
4. Live tests, `#[ignore = "spends tokens"]`, on the cheapest model: a text turn, a resumed turn, an approval allowed and
   denied if supported, an interrupt, and a call to an attached MCP server. Run them before you finish and report the
   result.
