# Hands-off computers (#228, #226, #227)

Server replies and behavior for grouping the board by project, preparing a computer for a project, and carrying on elsewhere when a computer goes to sleep. Written so desktop, iPhone, Android, and web clients can all follow the same contract.

## Project-grouped board (#228)

`GET /api/sessions` includes:
- `machines[].sessions[].project`: canonical project id (`p-...`) shared across all computers that hold a copy of the same repository, or `null` when unknown.
- `projects`: list of known canonical projects:
  ```json
  [
    {
      "id": "p-0123456789ab",
      "name": "switchboard",
      "copies": [
        {"machine": "studio", "label": "Studio", "folder": "switchboard"},
        {"machine": "laptop", "label": "Laptop", "folder": "work/switchboard"}
      ]
    }
  ]
  ```
- When `machines.length <= 1`, apps hide computer grouping controls and computer badges.
- When `machines.length > 1` and a project has only one entry in `copies`, apps display plainly that the project is only on that computer (for example, `Only on Studio`).
- Choose **Projects** or **Computers** on the desktop board. Switchboard remembers the choice.
- Sub-chats stay with the parent project. **No project** holds chats without a project ID. Two folders with the same name can belong to different projects.
- **New chat** in a project starts with a known copy and prefers an online computer. Check the folder before you start.

## Prepare a computer for a project (#226)

Inspects setup files read-only (`package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `Cargo.lock`, `uv.lock`, `requirements.txt`, `mise.toml`, `.tool-versions`, `.devcontainer/devcontainer.json`, `.env.example`), shows exact project-scoped commands, asks a person the first time, reports missing keys/accounts by name only, and remembers readiness per `(machine, folder, plan_hash)`.

### Inspect (read-only)

`GET /api/prep?machine=<m>&folder=<f>&project=<pid>` or `POST /api/prep` with `{"op": "plan", "machine": "<m>", "folder": "<f>", "project": "<pid>"}`:

```json
{
  "ok": true,
  "supported": true,
  "machine": "studio",
  "label": "Studio",
  "folder": "web",
  "setup_files": ["package-lock.json", ".env.example"],
  "steps": [
    {
      "id": "npm-ci",
      "label": "Install Node packages (npm)",
      "file": "package-lock.json",
      "command": ["npm", "ci"],
      "display": "npm ci"
    }
  ],
  "skipped_commands": [],
  "missing_tools": [],
  "missing_keys": ["STRIPE_SECRET_KEY"],
  "missing_accounts": [],
  "plan_hash": "<64-char sha256>",
  "ready": false,
  "ready_at": null,
  "needs_approval": true,
  "needs_copy_from": null,
  "scope": "project",
  "note": "Nothing outside this project folder will be changed."
}
```

### Run approved commands

`POST /api/prep` (person-only origin, never callable by a tool or chat):

```json
{
  "op": "run",
  "machine": "studio",
  "folder": "web",
  "approved": true,
  "plan_hash": "<64-char sha256>",
  "approved_commands": [["npm", "ci"]]
}
```

- Returns HTTP 403 if called from a non-person origin (tool/chat).
- Returns HTTP 400 if `approved` is not `true` or commands do not match the reviewed plan.
- Returns HTTP 409 with `{"need": "replan", "plan": ...}` if setup files changed since inspection.
- Returns `{"ok": true, "ready": true, "ready_at": ..., "plan_hash": "...", "results": [...]}` on success and remembers readiness so the next chat starts without waiting.

## Carry on when a computer sleeps (#227)

Off by default on every computer until a person turns it on in Settings. Saves checkpoints between replies only (never mid-step), using `#224` non-mutating workspace snapshots (secrets excluded). Continuing elsewhere creates an isolated worktree and warns that the sleeping computer may have newer work. When the sleeping computer wakes up, both copies are kept and pushing/deploying stays paused on both until a person resolves which copy to keep.

### Snapshot decoration (`GET /api/sessions` -> `failover`) and `GET /api/failover`

```json
{
  "enabled_machines": {"laptop": true},
  "safe_to_repeat": ["laptop:11111111-2222-3333-4444-555555555555"],
  "checkpoints": [
    {
      "key": "laptop:11111111-2222-3333-4444-555555555555",
      "machine": "laptop",
      "sid": "11111111-2222-3333-4444-555555555555",
      "folder": "app",
      "project": "proj-1",
      "title": "Build checkout",
      "at": 1700000000.0,
      "branch": "feat/work",
      "file_count": 2,
      "excluded_secrets": [".env"],
      "note": "Finished checkout form and tests.",
      "progress": "Tests pass",
      "safe_to_repeat": true
    }
  ],
  "forks": [
    {
      "id": "f-123456789abc",
      "orig_machine": "laptop",
      "orig_label": "Laptop",
      "orig_sid": "11111111-2222-3333-4444-555555555555",
      "dst_machine": "studio",
      "dst_label": "Studio",
      "dst_sid": "99999999-8888-7777-6666-555555555555",
      "dst_folder": "worktrees/snap-ck-123456789abc",
      "orig_woke": true,
      "state": "diverged",
      "push_blocked_orig": true,
      "push_blocked_dst": true,
      "warning": "Laptop may have newer work since this checkpoint. Pushing and deploying stay paused on both copies until you choose which copy to keep.",
      "resolution": null,
      "auto": false
    }
  ]
}
```

### Actions (`POST /api/failover`, person-only origin)

- `{"op": "setting", "machine": "laptop", "enabled": true}`: turn sleep failover on/off for one computer (HTTP 403 for non-person origins).
- `{"op": "mark_safe", "machine": "laptop", "sid": "<sid>", "safe": true}`: allow automatic carry-on for this specific chat when its computer sleeps and failover is on (HTTP 403 for non-person origins).
- `{"op": "checkpoint", "machine": "laptop", "sid": "<sid>"}`: save a checkpoint now (HTTP 409 if the chat is mid-step).
- `{"op": "carry_on", "machine": "laptop", "sid": "<sid>", "to": "studio"}`: materialize the saved checkpoint in an isolated worktree on `studio`, start a copy with a warning, and pause pushing/deploying on both copies.
- `{"op": "resolve", "fork_id": "f-...", "choice": "keep_moved" | "keep_original" | "keep_both", "primary": "moved" | "original"}`: resolve a diverged wake without deleting either copy's files; unblocks pushing/deploying on at most one copy.

### Preparing accounts and waiting for a chat

When a computer reports `prep_accounts`, preparation checks accounts assigned to that folder.
A caller can also pass `need_accounts` with the same account IDs for preview and approval.
For a project copied from elsewhere, the destination checks sign-in before running the commands.
An unknown sign-in means the check needs another try.

Check for `wait_awake` on both the server and the computer before sending a waiting message.
For a non-voice message to a listed chat, send `when` set to `idle`, `wake` set to false and
a stable message ID. The job waits for an online computer and an awake, idle chat.
Answer pending questions separately. The ordinary job timeout still applies. Check the
job before trying again if the connection drops.
