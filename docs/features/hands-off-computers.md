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
- When `machines.length > 1` and all entries in a project’s `copies` name the same computer, apps display plainly that the project is only on that computer (for example, `Only on Studio`).
- New chat starts on Auto when several computers can take the work. On Android, tap **Where and why?** to preview the rules or **Computer** to choose. The server checks again at start.
- Choose **Projects** or **Computers** on the desktop board. Switchboard remembers the choice.
- Sub-chats stay with the parent project. **No project** holds chats without a project ID. Two folders with the same name can belong to different projects.
- **New chat** in a project starts with a known copy and prefers an online computer. Check the folder before you start.

## Prepare a computer for a project (#226)

Inspects setup files read-only (`package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `Cargo.lock`, `uv.lock`, `requirements.txt`, `mise.toml`, `.tool-versions`, `.devcontainer/devcontainer.json`, `.env.example`), shows exact project-scoped commands, requires approval before running commands, reports missing keys/accounts by name only, and remembers readiness per `(machine, folder, plan_hash)`.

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
  "note": "You see the commands here. They can run project and package scripts whose contents are not shown. These scripts can change files and tools outside this folder."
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
- Returns HTTP 400 if `approved` is not `true` or the command list is malformed.
- A changed plan can return HTTP 409. Check for `need` set to `replan` and a replacement `plan`. If the source changed before copying, request a new preview.
- Check `ready` even if `ok` is true. Commands can finish while keys, tools or accounts are still missing. Check `missing_keys`, `missing_tools` and `missing_accounts`. A ready result includes `ready_at` and `plan_hash`.

## Carry on when a computer sleeps (#227)

The computer setting starts off. A chat can override the computer’s default for saving between replies. Saving a checkpoint leaves pushes enabled. An automatic move also requires the computer setting and permission to repeat that chat.

A move creates a separate worktree. Switchboard pauses its own pushes and deployments for both copies until a person chooses one after the original reconnects. Direct Git pushes depend on a guard on each computer. See [the limits of the pause](working-together.md#carry-on-when-a-computer-sleeps).

### Snapshot decoration (`GET /api/sessions` -> `failover`) and `GET /api/failover`

```json
{
  "enabled_machines": {"laptop": true},
  "reply_saves": ["laptop:11111111-2222-3333-4444-555555555555"],
  "large_saves": [],
  "pending_saves": [],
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
- `{"op": "reply_saves", "machine": "<machine>", "sid": "<sid>", "enabled": true}` sets the chat’s save preference. Use false to turn it off.
- `{"op": "release_guard", "machine": "<machine>", "sid": "<sid>"}` requests release of the direct Git guard for that copy. Check the computer before assuming it has applied the change.
- `{"op": "mark_safe", "machine": "laptop", "sid": "<sid>", "safe": true}`: allow automatic carry-on for this specific chat when its computer sleeps and failover is on (HTTP 403 for non-person origins).
- `{"op": "checkpoint", "machine": "laptop", "sid": "<sid>"}`: save a checkpoint now (HTTP 409 if the chat is mid-step).
- `{"op": "carry_on", "machine": "laptop", "sid": "<sid>", "to": "studio"}`: materialize the saved checkpoint in an isolated worktree on `studio`, start a copy with a warning, and pause pushing/deploying on both copies.
- `{"op": "resolve", "fork_id": "f-...", "choice": "keep_moved" | "keep_original" | "keep_both", "primary": "moved" | "original"}`: choose or change which copy can push and deploy through Switchboard. Both sets of files stay. With `keep_both`, `primary` defaults to `moved`. Resolution requests release of both direct Git guards.

### Preparing accounts and waiting for a chat

When a computer reports `prep_accounts`, preparation checks accounts assigned to that folder.
A caller can also pass `need_accounts` with the same account IDs for preview and approval.
With `prep_names` and a source list of required keys, the destination checks key and account names before copying. Tools are checked after copying.
An unknown sign-in means the check needs another try.

Check for `wait_awake` on both the server and the computer before sending a waiting message.
For a non-voice message to a listed chat, send `when` set to `idle`, `wake` set to false and
a stable message ID. The job waits for an online computer and an awake, idle chat.
Answer pending questions separately. The ordinary job timeout still applies. Check the
job before trying again if the connection drops.
