# Switchboard HTTP API contract (#211)

This folder holds the machine-checked description of Switchboard's server HTTP API, generated directly from `server/*.py` and verified against live stand-in replies and the Rust, Swift, and Kotlin clients.

## Files

- `schema.json` -- Every `/api/*` route extracted from `server/*.py`, the top-level response fields and types captured from live in-process server calls, and the client wire field contracts checked for Rust (`sb-core`), Swift (`ios/Shared/Core`), and Kotlin (`android-native/core`).
- `fixtures.json` -- Made-up data covering every chat and computer state (`waiting`, `busy`, `warm`, `cold`, `stalled`, `held`, `stopped`, `sub`, `offline`, `shared_files`, `project_notes`, and standard errors) for UI design work.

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
