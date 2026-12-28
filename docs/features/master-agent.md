# Master agent jobs

A Claude Code or Codex master plans a job, starts workers and reviews commits. The
server saves the job, worker launch tickets, task list, events and merge queue in
`master_jobs.json`. Use helpers that advertise `master_pinned`.

## From a goal to one draft on desktop and iPhone

Choose one of the two starts below after **Estimate job**. Plan approval needs a goal with no supplied tasks or GitHub issues. The combined draft option needs GitHub issues.

1. Start an integration branch at the GitHub default branch tip. Make sure nobody
   has it checked out. Use the same project and branch on each worker computer.
2. Enter the goal and leave the task list empty. After the estimate choose
   **Plan first, wait for my approval**. Open the job, read the steps,
   choose **Edit plan** if needed, then **Approve plan**. If the master updates
   the plan during editing, copy your edits and reopen the saved plan.
   **Start job** keeps the usual immediate start.
3. For a list of GitHub issues, choose **Start job for one draft pull request**
   at the estimate instead. The master can combine checked issues locally.
4. Open a worker to see why its agent was chosen. With both providers signed in,
   automatic selection favors Codex for implementation and tests and Claude for
   wording and review. A specific agent or model takes precedence.
5. For related questions in reports, answer in the main chat once and say which
   workers the answer covers. The master sends separate replies. Check each
   live permission request in its own chat. A failed turn or plan limit appears
   under **Needs attention**. Open that chat before deciding whether to retry
   or ask the master to replace the worker.
6. Check the final review and compare any attached pictures. Push the displayed
   integration commit to GitHub yourself. Choose **Open one draft pull request**.
   Finish all tasks first. At least one worker must have merged. All other
   workers must have merged or stopped. The default branch must still be at
   the starting commit. If the draft is
   unconfirmed, look on GitHub. Switchboard never merges the draft.

## Starting and stopping

On the desktop, open Jobs, then New job. Choose the master agent and computer.
Enter a project folder and integration branch. Give a list of tasks, choose
GitHub issues, or leave tasks blank for the master to plan. The new form
keeps a list you supply fixed. Choose **Use only this computer** to restrict
worker placement. Home workers need separate permission. Review **Estimate job**
before choosing **Start job**. The estimate covers workers. The master,
reviewers and retries also use the selected accounts. After a lost reply,
retry the same start on that page or check Jobs before starting again.

On iPhone, open **Chats > Jobs > New job**. Choose Claude Code or Codex
and a computer. Enter the project folder and an existing integration branch
that nobody has checked out. Pick GitHub issues, enter tasks separated by
commas or leave the list blank for the master to plan. Tap **Estimate job**,
review the estimate and choose how to start. You can also open a job from its master chat.

On Android, open the chat filter menu and choose **Jobs**. You can open an
existing job, see its workers, open their chats, refresh, pause, resume or stop.

Stop keeps the report and launch and merge receipts. The server retains
the job in `master_jobs.json` and normally keeps the previous file in
`master_jobs.json.bak`. These files may include private reports, issue
text, folder paths and pictures. There is no automatic expiry.


Choose a repository inside the shared folder and a local integration branch that
is not checked out anywhere. Send a unique `request_id` of 12 to 80 letters,
digits, underscores or hyphens. Repeat the same body and ID if the reply is lost.
To replace a confirmed dead master, send its current `master.job` as `expected_job`.

With no computer selected, the master uses Auto among eligible computers that meet the job
limits. It will not create a project folder. The job event records the reason for the choice.
A retry of the same request returns the saved job even if that computer goes offline.

Pause blocks new launches and merges. Running workers continue. Stop cancels
queued work and asks each computer to stop its chats. Retry after reconnecting if
a chat or a merge is unconfirmed. Keep the folders until you have reviewed the
work and confirmed that the chats have stopped.

## Workers and questions

Only the current master can use the `workers` tool with its helper grant.
The grant assumes a trusted computer and OS account. Chats sharing that account
are not isolated from one another's files. Nested delegation through this tool is unavailable.

- Save the plan with `tasks`. Use `start` with a stable `call_id` for each task.
  Each worker gets a branch under `sb/<job>/<worker>` and a folder under
  `.switchboard-worktrees/<job>/<worker>` inside the shared folder.
- Poll `list` for workers and events. Ignore event sequence numbers already seen.
  Use `read` to check a report. Workers stay on the job page. If the master stops, open the job to see unanswered questions.
  Use `escalate` for a question that needs attention. Answer directly in the
  worker chat. Use `message` with a stable `call_id` for an idle worker, including
  one that ended its report with a question. Live prompts need a person.
  Check the worker chat if delivery is uncertain. A follow-up requires a fresh review.
- Use `stop` or `replace` for an individual worker. Review the saved folder
  before removing it. Switchboard keeps branches and worktrees.

## Checking a job

Set each task's `check` to `review` (default), `command`, `both` or `person`.
Use a helper with `master_checks`. A reviewer starts in a new chat and a separate
checkout of the worker commit. Switchboard prefers another signed-in provider.
The reviewer gets the task and the commit range. Only a complete JSON object
with `result` set to `passed` or `failed` and a nonempty `reason` counts.
The reviewer uses the selected account's plan or billing.

In the worker details, save one command per computer and project folder.
It applies to jobs that choose command checks in that folder. Clear it by
saving an empty field. Enter the program and arguments without shell operators.
Only use commands you trust with the worker's code. The program runs as your
user in the worker checkout. Switchboard stops it after one minute and returns
only the exit status. Without a saved command, a review runs instead.

Failed work goes back to the same chat up to `retries` times (default two).
An unconfirmed start keeps its ticket. Check the chat before acting again.
The job lists checked, failed, unchecked and manual work separately. A final
review checks the integration branch against the job's starting commit.
The helper removes a clean, unchanged review checkout after a review. If it
cannot verify the checkout, it keeps it for you to inspect.

Attach up to eight PNG pictures to the final report. The home computer
saves them with the integration commit and keeps the last eight earlier
attachments. Anyone who can open the job can see them. Check the pictures
yourself. Switchboard checks the file and commit, but cannot tell what the
picture shows. Attaching pictures does not use an agent plan.

## Choosing tasks

Use a plain task list or select a GitHub `owner/repository` with `numbers` or
a single `label` before starting workers. The integration computer uses its
signed-in GitHub CLI. The server reserves each issue by repository ID and
number when assigning it. The master uses its task ID. The worker sees the
issue as quoted data. Only the person can choose commands or change policy.

For separate issue drafts, push the reviewed branches yourself before choosing **Open draft pull request**.
The draft links the issue. Set `comments` to true when importing to also post
a link on the issue. This is off by default. Check GitHub if the reply is lost.
Switchboard does not automatically push or merge a GitHub pull request.

## Merging

Review the worker commit and the integration commit from `read`. Pass both full
IDs as `head` and `base_head` to `merge`. Wait for a passed check on that pair. The integration branch cannot be `main`. For remote work, both repositories need the same
starting commit. The helper sends the branch as a Git bundle.

The queue runs in order. Git prepares the merge without changing a checkout.
The helper updates the integration branch only from the reviewed commit.
A conflict sends the worker one follow-up with the file names while the job is running.
If the worker cannot take it, check the job events and the worker chat.
Review changes again after a conflict. After an interruption, choose
**Check and compare copies** on the job page. Switchboard checks the reviewed
commits and shows both versions of up to four conflicting text files. Long
previews stop at 4,096 characters. For other files, use the commit IDs in the
repository. The comparison leaves the branches and queue alone.

A retry after a lost reply checks for the reviewed work or confirms a conflict.
It never applies the merge again or sends another worker message. An unresolved
merge holds the queue for manual inspection.

Open a merged worker's details to remove its clean folder and keep its branch.
Its computer must confirm that every commit is in the integration branch.
Changes, extra files and ignored files keep the folder in place.

## If the master stops answering

Workers stay under the job on the board. The master gets the first chance to answer.
If it stops, the job is paused or a limit or an unclear send holds the question back, open
the job to see it, then open the worker chat to answer. A reviewer asking for permission can
still appear separately. The job keeps its saved tasks and folders.
Replacement requires an explicit request after the old master is confirmed stopped. Check the
job before requesting a replacement.

## Limits and usage

There is no default worker, token or time cap. Worker placement skips the home
computer unless `allow_home` is true or its entry in `machines` is positive.
Final review runs on the computer with the integration branch, even when it is
the home computer. Computer caps and free space requirements still apply.
Set `max_workers`, `machines`, `total_workers` or `batch_size` to restrict new
starts, including replacements. Set `min_free_mem_mb` and `min_free_disk_mb`
to check available space before starting. Changing these limits leaves existing
workers running. These settings apply only to the job's workers.

On desktop and iPhone, choose limits before you estimate the job. The estimate
shows which computers have room. If a disk reading is missing, try the estimate
again after the next refresh. Leave a field blank to set no limit.

`time_s` counts seconds from job creation, including pauses. `usage_tokens`
counts reported tokens across the master, previous masters, workers and reviews.
When either limit is reached, running chats can finish. New starts, follow-ups,
reviews and retries wait. You can remove a limit on the job page.

Open the job to see each worker's count. A queued worker hasn't used any tokens.
If a chat has started and its count is missing, the total is unknown. With a
token limit, new work waits until the missing counts arrive. Older helpers may
never send them. Reports can lag, and a running chat can go over the limit.
Weekly weighted usage is a separate estimate.

## HTTP API for apps

`GET /api/sessions` includes `master_jobs` (summary list) and attaches `master_job` (and `master_escalated` when open) onto each master chat's session row. `features` includes `"master_jobs"`.

| Method and path | Body / response |
|---|---|
| `GET /api/master` | `{ok, jobs: [...]}` summary list of all master jobs, newest first. |
| `GET /api/master/<id>` | `{ok, job: {...}}` full job detail including hidden `workers`, `tasks`, `merge_queue`, `events`, `limits`, `usage`, and `escalated_questions`. |
| `POST /api/master/estimate` | Body: `{goal, folder?, tasks?, planned_workers?, limits?}`. Returns `{ok, preview: true, limits, home_machine, home_excluded_by_default, estimate: {planned_workers, estimated_tokens_per_worker, estimated_total_tokens, estimated_minutes, machines}, warnings}`. |
| `POST /api/master` | Body: `{request_id, goal, folder, base_branch, machine?, agent?, model?, account?, tasks?, limits?, preview?, review_plan?, combined_pr?}`. Starts a master job (or returns the estimate when `preview: true`). |
| `POST /api/master/<id>/checks` | App only. Use `cleanup` with `worker` to remove a merged folder. Other actions are `approve_plan`, `job_pr`, `tasks`, `issues`, `mode`, `command`, `retries`, `check`, `inspect`, `override`, `pr` and `final`. Override and PR require the displayed worker and both commit IDs. |
| `POST /api/master/<id>/pause` | Pause the job. Starts nothing new; running workers continue. |
| `POST /api/master/<id>/resume` | Resume a paused job and drain queued workers and merges. |
| `POST /api/master/<id>/stop` | Stop all workers and the master, cancel queued work, and keep the worktrees. |
| `POST /api/master/<id>/replace_master` | Body: `{expected_job, machine?, agent?, model?, account?}`. Replaces a dead or stopped master from saved state. |
| `POST /api/master/<id>/limits` | Body: `{limits: {...}}`. Updates user-set limits on the job. |
| `POST /api/master/<id>/answer` | Returns 409. Answer in the worker chat. |
| `POST /api/master/tool` | Internal endpoint used by the helper's `workers` MCP tool. |
