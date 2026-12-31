# Alpha 5 ↔ YNI shared ledger

Both leads read `alpha5.md` and `yni.md` in `../Yom-coordination` at session
start, before overlapping edits or integration, and at each milestone. This
is the shared checkout of `coordination/alpha5-yni`, not a branch to merge.
From other worktrees locate it with `git worktree list`.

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
