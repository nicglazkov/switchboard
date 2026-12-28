# Switchboard HTTP API contract (#211)

This folder holds the machine-checked description of Switchboard's server HTTP API, generated directly from `server/*.py` and verified against live stand-in replies and the Rust, Swift, and Kotlin clients.

## Files

- `schema.json` -- Every `/api/*` route extracted from `server/*.py`, the top-level response fields and types captured from live in-process server calls, and the client wire field contracts checked for Rust (`sb-core`), Swift (`ios/Shared/Core`), and Kotlin (`android-native/core`).
- `fixtures.json` -- Made-up data covering every chat and computer state (`waiting`, `busy`, `warm`, `cold`, `stalled`, `held`, `stopped`, `sub`, `offline`, `shared_files`, `project_notes`, and standard errors) for UI design work.

## Coverage

Each operation has a contract revision. Version 1 means the first documented shape, independent of the app release.
Request bodies and queries describe one example. Other choices can have different replies.
An observed reply came from the server with stand-ins for its computers. Other replies describe selected fields only.
A null response means the shape is unknown. The generator lists paths without any reply shape and operations without a probe.
A covered path can still have other methods or options. The nested checks follow the board to its computers and chats.
The fixtures include request samples, worker states, delivery outcomes and a transcript page.

## Rule for changing the API without breaking older apps

1. **Additive only on existing routes.** Any new request or response field must be optional with a safe default so older desktop, iPhone, and Android apps keep working without updating.
2. **Never rename, retype, or remove a field** an older app reads. When behavior changes incompatibly or a client needs to know a feature exists before calling it, announce a capability string in `GET /api/sessions` `features[]` (and per-computer `machines[].features[]`).
3. **Clients ignore unknown fields** (`#[serde(default)]` in Rust, optional/defaulted `Decodable` in Swift, `ignoreUnknownKeys = true` in Kotlin).
4. **Update the contract in the same commit.** Whenever you add/remove a route or change a top-level response field, run:
   ```sh
   python3 scripts/api_spec.py --write
   python3 -m unittest tests.test_api_contract -v
   ```
   `tests/test_api_contract.py` fails automatically when code and `docs/api/schema.json` drift apart.

## Optional fields in usage, pull requests and evidence

- Each summary forecast can include `provider` and `group`. An empty group covers the account. A named group covers only that model pool. Clients scheduling an account reset use the account-wide forecast.
- An account usage report can include `usage_id`. Clients compare the 32 hexadecimal characters only within the same provider. Continue using the machine and account ID for commands.
- A watch event can include `source`, a GitHub link. After a fix request, `result` can include the latest check state and revision. A passing check alone does not establish that the requested change was made.
- The evidence operation `previews` returns `previews`, a list of up to 100 eligible PNG names in the project root. It reads no image contents. The manual file name field still works with older helpers.
