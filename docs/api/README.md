# Switchboard HTTP API contract (#211)

This folder holds the machine-checked description of Switchboard's server HTTP API, generated directly from `server/*.py` and verified against live stand-in replies and the Rust, Swift, and Kotlin clients.

## Files

- `schema.json` -- Every `/api/*` route extracted from `server/*.py`, the top-level response fields and types captured from live in-process server calls, and the client wire field contracts checked for Rust (`sb-core`), Swift and Kotlin. The phone clients are outside the public repository.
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
- Only a verified sign-in can supply a shared usage ID. Keep anonymous readings separate even when plans and reset times match. A limit with a null \`pct\` is unavailable. Optional \`previous_at\` gives the sample time of an older number from that same window. Optional \`added_at\` gives the time the provider returned at least one percentage point. Both times are Unix seconds.
- Posting an empty object to \`/api/usage/refresh\` requests a fresh reading from all online sign-ins. The reply retains the default usage shape. Reload sessions and accounts for the individual readings. An explicit non-default account still selects that account.
- A watch event can include `source`, a GitHub link. After a fix request, `result` can include the latest check state and revision. A passing check alone does not establish that the requested change was made.
- The evidence operation `previews` returns `previews`, a list of up to 100 eligible PNG names in the project root. It reads no image contents. The manual file name field still works with older helpers.

## Second opinion

On `POST /api/chat-evidence`, a `status` reply with `followups: true` supports linked turns. For both `preview` and `start`, pass the previous review ticket in `ref` and the question in `summary`. Use the new preview ticket for `start`. Check that the preview returns the requested `parent` before sending. Leave out `ref` for a new conversation.

Follow-up records carry `parent` and `question`. Preview includes the entire proposed prompt. Status returns only the new question in that turn's prompt. Follow parent tickets within the same computer and chat to read earlier turns. Missing capability means that the client can still open saved reviews and start independent reviews.

## Reading the probes

An observed reply comes from an in-process request with a temporary home and simulated computers. The probes use stand-ins for the hub, notification delivery and process launches. A job ticket shows submission only. The probes never run the requested work. The upload example uses the phone JSON body. The PNG icon and the retired master answer action use HTTP response descriptions in `operations`. The latter returns 409 and directs the person to the worker chat.

`uncovered_paths` counts paths with no described response. `unverified_operations` counts individual methods without an in-process example, even when another method uses the same path. `optional_response_fields` lists selected nested fields that can be absent on older versions.

- Use `compare=1` for project note comparisons. Add `include_local=1` to review notes from the current computer as separate rows, even when no other computer has a copy. Different contents under the same filename can come from different agents. Saving or removing a version changes the reviewed copy on the home computer. Original files stay in place. To choose a copy, send `action=choose`, the winning `note_id`, the losing `other_id`, the current revision and the original machine and chat or folder to `/api/shared_files/note`. Refresh after a conflict.
- A schedule can include `hold_reason` when its last run cannot be verified. Keep the overlap check in place.
- On the master checks route, send `action=inspect_conflict` and the merge ID as `merge`. The matching merge entry can include `copies` for this reply only.

## Voice interruption context

For a board turn on `POST /api/voice_mode` with `op: "board"`, the optional boolean `helper` defaults to false. When on, an unmatched board question can use Claude Haiku on the person's plan. The lookup can include the question, previous exchange, titles and states of up to 20 live chats and up to three short replies. A reply with `looking: true` and `watch: true` means a read-only lookup is in progress. Poll with the same session, ticket and helper setting and an empty text. On interruption send `text: "cancel"` with that ticket and ignore any late poll. An open proposal uses the usual confirmation and a new ticket. Clients that do not use Board helper can omit `helper`.

For a spoken call that supports countdowns, send `"counts": true` on every `POST /api/voice_mode` board turn, including polls. Use one `X-Request-Id` per turn and reuse that ID only for the same request. Omitting `counts` keeps the original confirmation flow.

A reply with `confirm: true`, a `ticket` and `"go": {"after": 3, "title": "Starting a new chat", "detail": "Claude Code, Laptop, project Garden"}` announces one action in `say`. The announcement has at most 12 words, the title at most five words and the detail at most 60 characters. Start counting after speech finishes. Poll with empty text and the same ticket during the count. A matching poll keeps the timer running. If the check fails, stop counting and read the reason. On speech, interrupt the timer and send the person's words normally with the ticket. Send `"text": "cancel"` to cancel. A corrected request or a question can produce another announcement.

After three quiet seconds send `"text": "yes", "heard": true, "auto": true` with that session and ticket once. Only a ticket issued with `go` allows this. Choices, permissions and agent questions never count down. Follow `watch` by polling with the ticket. On `"focus": {"machine": "desk", "sid": "example"}`, stay in the call and continue in that chat. The first focus after a new chat starts may also include `started: true`.

For a single-chat `POST /api/voice_mode` turn with `op: "next"`, send `cut: true` and the confirmed end of the spoken reply in `heard`. An empty string means no complete words were confirmed. Omit both fields for an uninterrupted turn. Where the reader reports audio frames without word markers, optional `played_ms` gives nonnegative whole milliseconds played into the interrupted segment after the confirmed text. It excludes time on pause. A missing value means there is no such timing measurement. Older clients can still send just the words. The helper associates this context with the next matching message. No microphone audio is included.

## Master job plans and drafts

An estimate with `plan_version >= 3` supports two optional start choices.
Send `review_plan: true` without tasks or issues to start only the master.
While `job.plan_pending` is true, the master saves proposals with the tasks tool.
Each proposal replaces `job.plan_token`. On the app checks route, send
`action=approve_plan` with the displayed `plan_token` and optionally a replacement
`tasks` array of titles. A changed proposal returns 409. The approved plan uses
the saved task IDs returned in the reply. Each launched worker can include
`agent_reason`. A report question has `question.from_report` set to true.

Send `combined_pr: true` when starting from issues to combine reviewed work
without individual drafts. Plain jobs and combined issue jobs accept
`action=job_pr` on the app checks route with the reviewed final `head` and,
for plain jobs, `github` as owner/repository. Push the integration branch
first. The helper checks the starting and reviewed commits against the default
and integration branches on GitHub. Read `job.job_pr` for the receipt.
If delivery is uncertain, inspect GitHub. Do not repeat the request.
