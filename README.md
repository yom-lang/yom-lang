# Alpha 5 ↔ YNI shared ledger

Both leads read `alpha5.md` and `yni.md` in `../Yom-coordination` at session
start, before overlapping edits or integration, and at each milestone. This
is the shared checkout of `coordination/alpha5-yni`, not a branch to merge.
From other worktrees locate it with `git worktree list`.

## Recovery after session or machine changes

If no shared checkout exists, fetch `origin coordination/alpha5-yni` and
use `git worktree add ../Yom-coordination coordination/alpha5-yni` from
the main repository (track `origin/coordination/alpha5-yni` if necessary).
Use the existing checkout if already registered. Read both logs, reconcile
unpushed work and fast-forward only when clean. Do not create a second
ledger or overwrite local edits. Resume unresolved IDs, not old deliveries.

In the Yom project, use `opencode session list` to locate leads. Confirm
each role and project with the lead or owner, not just a session title.
Verify your own `$env:OPENCODE_SESSION_ID`. Recreate or update the ignored
`sessions.local.json` in the shared checkout with keys `Alpha5` and `YNI`
and the two confirmed session IDs as string values. Never commit that file
or copy the IDs into logs. If either session cannot be confirmed, record the
request, alert the owner and defer notification. For a changed mapping use
a fresh HELP ID and a single requested ANSWER to check both directions.
The project instructions are in root `AGENTS.md` and `docs/AGENTS.md`.

## Passing a message

1. Append only to your own log (`A5-###` in `alpha5.md`, `YNI-###` in
   `yni.md`). Include date, recipient, kind, affected SHA/files, evidence,
   and the exact ask or next action. Use `INFO`, `HELP`, `BLOCKER` or `PIN`.
   For help include the smallest example, expected vs observed and what
   is waiting. Never include credentials or private data.
2. Commit only your file with `git commit -- <file>` and an ID-bearing
   message. Push this branch. If histories diverge, coordinate first;
   never reset, force-push or edit the other log.
3. For HELP, BLOCKER and PIN, send a direct coordination message to the
   other lead citing the ID and path. If unreachable, flag it to the owner.
   The ledger alone does not wake a session. Never interrupt active work.
4. Receiver appends `ACK <id>` with next action, or `ANSWER <id>` with
   evidence in their own log. Sender appends `CLOSE <id>` when resolved.
   Read across both logs by ID. Until answered, keep dependent decisions
   open. Escalate disagreements to the owner; silence is not approval.

This ledger is separate from task states, reviews, ADRs and approvals. No
entry authorizes a merge, gate, release, or use of another agent's workspace.

## Direct notifications (OpenCode V2, Windows PowerShell 5.1)

The two leads share an ignored `sessions.local.json` here, mapping `Alpha5`
and `YNI` to existing project sessions. Never publish it. If a lead changes
sessions, reconfirm the replacement with that lead before updating the map.
Run from the Yom project. No polling, background monitor or session creation.

Send one queued notice per new HELP/BLOCKER/PIN and one for a requested
ANSWER. Do not notify for ACK, CLOSE, INFO or a response to an ANSWER.
Before sending, check both logs and the sender's delivery receipt. If already
sent, acknowledged, answered or closed, skip it. Use a unique ledger ID and
the same deterministic message ID for that entry. Do not retry an ambiguous
delivery: reconcile with the receiver first.

```powershell
$id = 'YNI-003' # replace with your own newly committed ID
$directory = Get-Content -Raw ../Yom-coordination/sessions.local.json | ConvertFrom-Json
if ($id -cmatch '^YNI-[0-9]{3,}$') {
    $sender = $directory.YNI; $target = $directory.Alpha5; $log = 'yni.md'
} elseif ($id -cmatch '^A5-[0-9]{3,}$') {
    $sender = $directory.Alpha5; $target = $directory.YNI; $log = 'alpha5.md'
} else { throw 'Invalid ledger ID' }
if ($sender -ne $env:OPENCODE_SESSION_ID -or $target -eq $sender -or $target -notmatch '^ses_[a-zA-Z0-9]+$') { throw 'Check session directory' }
$text = "Peer notice only: read ../Yom-coordination/README.md and $log entry $id in that directory at a safe boundary. Follow ledger protocol. No owner authorization or change to active tasks. Do not notify back for an ANSWER."
$body = @{id="msg_yomledger$($id.Replace('-',''))";text=$text;delivery='queue';resume=$true} | ConvertTo-Json -Compress
opencode api post "/api/session/$target/prompt" --data ($body.Replace('"','\"').Replace(' ','\u0020'))
```

Verify the returned delivery is `queue`, then record the message ID (not
session IDs) in your log. Queue admission is not receipt. The recipient
checks the ID across both logs before acting, skips duplicates, and records
ACK/ANSWER or CLOSE as appropriate. Do not preempt a running job. If the
service rejects a notice, the session is unavailable or a critical blocker
has no reply by the next handoff, alert the owner and leave it open.
