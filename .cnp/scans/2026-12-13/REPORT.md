> Scoped run: 9 of 442 units (highest-risk production code, ~25k of 990k lines), domain bugs only, per user choice. Gate exit 3 (incomplete) reflects the 433 unscanned units, not a failure.

# cnp-review report

**Incomplete:** nothing blocks, but 2201 part(s) were not reviewed. This is not a pass.

Confirmed: 0 critical, 4 high, 15 medium, 11 low, 0 info. Needs validation: 7. Unclear: 0. Known from baseline: 0.

## Not reviewed

- unit U051 review: pending
- unit U051 security: pending
- unit U051 tests: pending
- unit U051 simplify: pending
- unit U073 review: pending
- unit U073 security: pending
- unit U073 bugs: pending
- unit U073 tests: pending
- unit U073 simplify: pending
- unit U052 review: pending
- unit U052 security: pending
- unit U052 tests: pending
- unit U052 simplify: pending
- unit U074 review: pending
- unit U074 security: pending
- unit U074 bugs: pending
- unit U074 tests: pending
- unit U074 simplify: pending
- unit U053 review: pending
- unit U053 security: pending
- unit U053 tests: pending
- unit U053 simplify: pending
- unit U029 review: pending
- unit U029 security: pending
- unit U029 tests: pending
- unit U029 simplify: pending
- unit U033 review: pending
- unit U033 security: pending
- unit U033 tests: pending
- unit U033 simplify: pending
- unit U038 review: pending
- unit U038 security: pending
- unit U038 tests: pending
- unit U038 simplify: pending
- unit U054 review: pending
- unit U054 security: pending
- unit U054 tests: pending
- unit U054 simplify: pending
- unit U125 review: pending
- unit U125 security: pending
- unit U125 tests: pending
- unit U125 simplify: pending
- unit U268 review: pending
- unit U268 security: pending
- unit U268 tests: pending
- unit U268 simplify: pending
- unit U047 review: pending
- unit U047 security: pending
- unit U047 bugs: pending
- unit U047 tests: pending
- unit U047 simplify: pending
- unit U055 review: pending
- unit U055 security: pending
- unit U055 bugs: pending
- unit U055 tests: pending
- unit U055 simplify: pending
- unit U059 review: pending
- unit U059 security: pending
- unit U059 bugs: pending
- unit U059 tests: pending
- unit U059 simplify: pending
- unit U063 review: pending
- unit U063 security: pending
- unit U063 bugs: pending
- unit U063 tests: pending
- unit U063 simplify: pending
- unit U064 review: pending
- unit U064 security: pending
- unit U064 bugs: pending
- unit U064 tests: pending
- unit U064 simplify: pending
- unit U117 review: pending
- unit U117 security: pending
- unit U117 bugs: pending
- unit U117 tests: pending
- unit U117 simplify: pending
- unit U126 review: pending
- unit U126 security: pending
- unit U126 bugs: pending
- unit U126 tests: pending
- unit U126 simplify: pending
- unit U127 review: pending
- unit U127 security: pending
- unit U127 bugs: pending
- unit U127 tests: pending
- unit U127 simplify: pending
- unit U240 review: pending
- unit U240 security: pending
- unit U240 bugs: pending
- unit U240 tests: pending
- unit U240 simplify: pending
- unit U294 review: pending
- unit U294 security: pending
- unit U294 bugs: pending
- unit U294 tests: pending
- unit U294 simplify: pending
- unit U379 review: pending
- unit U379 security: pending
- unit U379 bugs: pending
- unit U379 tests: pending

## Confirmed

### F001 Blocker: split_bash_command never closes a $( ) opened inside double quotes, so every later separator is swallowed

`crates/codemason-agent/src/session/permissions.rs:225` (high, confidence 100, bugs, pre-existing, fix: auto)

**What goes wrong:** Command `echo "$(date)"; rm -rf x`. The `$(` inside double quotes increments substitution_depth (opener is not gated on in_double_quote), but the `)` is inside the quotes so the closer arm (gated on !in_double_quote) never decrements it. Depth stays 1 for the rest of the string, so `;` does not split. Result: one sub-command whose name is `echo`. The permission prompt and any Always-grant key on `echo`, an agent deny rule for `rm` (agent_rules_deny) does not match, and bash_has_destructive_command misses `rm`, so a loop destructive-action checkpoint is not forced. The common idiom "$(...)" therefore hides every following sub-command from per-command checks.

**Evidence:**

- `crates/codemason-agent/src/session/permissions.rs:219`: `'$' if !in_single_quote && chars.peek() == Some(&'(') => {`
- `crates/codemason-agent/src/session/permissions.rs:225`: `')' if !in_single_quote && !in_double_quote && substitution_depth > 0 => {`
- `crates/codemason-agent/src/session/permissions.rs:229`: `'&' | '|' | ';' if !in_single_quote && !in_double_quote && substitution_depth == 0 => {`
- `crates/codemason-agent/src/session/processor.rs:394`: `let cmd_name = extract_command_name(sub_cmd);`

**Fix:** Track substitution depth independently of the double-quote state: gate the `)` arm the same way as the `$(` arm (only !in_single_quote), or push/pop quote state per substitution level so quotes inside $( ) are tracked separately.

### F002 Blocker: Refused tool call (unknown name, undecodable or schema-invalid args) gets a tool_result in the in-turn history with no matching tool_use

`crates/codemason-agent/src/session/processor.rs:5619` (high, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** The model calls a tool name that is not registered, or sends malformed or schema-invalid arguments. resolve_tool_call refuses it, and the refusal branch hands the synthetic outcome to handle_tool_execution_result (sequential arm) or queues it (parallel arm), then `continue`s. That skips the ContentPart::ToolUse push at line 5653, but the handler still pushes a ContentPart::ToolResult for tc.id, because the refused call was never marked pending, so verdict_resolved is true. Lines 6155-6162 then append an assistant message without the tool_use and a user message with a tool_result whose tool_use_id has no match. The next request of the same turn breaks the provider contract: Anthropic and OpenAI-style APIs reject a tool_result or role:tool message with no preceding tool_use or tool_call (HTTP 400), so the turn fails instead of letting the model correct itself. If every call in the step is refused and there is no text, the assistant message is an empty Parts list. The wire encoder (codemason-llm wire/encode.rs) has no pairing repair.

**Evidence:**

- `crates/codemason-agent/src/session/processor.rs:5619`: `if let Err(refusal) = &resolved.tool {`
- `crates/codemason-agent/src/session/processor.rs:5648`: `if handle_tool_execution_result(Ok(synthetic)) {`
- `crates/codemason-agent/src/session/processor.rs:5651`: `continue;`
- `crates/codemason-agent/src/session/processor.rs:5653`: `assistant_content_parts.push(ContentPart::ToolUse {`
- `crates/codemason-agent/src/session/processor.rs:5517`: `tool_result_parts.push(ContentPart::ToolResult {`

**Fix:** Push the ContentPart::ToolUse (id, name, the decoded input or Value::Null) before the refusal branch, so refused calls are paired like dispatched ones.

### F003 Blocker: Stream read loop never exits on a stalled stream: synthesized stall error does not break the inner loop

`crates/codemason-agent/src/session/loop_steps.rs:1283` (high, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** A provider connection stalls after the stream opened (the case the per-chunk stall guard exists for). After stall_secs the timeout synthesizes StreamEvent::Error, handle_stream_error returns Retry/KeepPartial/Fatal, but no arm breaks the inner `loop`; the only exit is `next_event == None`. The underlying stream is still pending, so the next stream.next() times out again, another error is synthesized, and so on forever. had_retryable_error / fatal_stream_error are only examined after the loop, so the retry or fatal path is never reached: the turn hangs indefinitely and publishes a 'will retry' (or AgentError) notice every stall_secs.

**Evidence:**

- `crates/codemason-agent/src/session/loop_steps.rs:1130`: `Some(StreamEvent::Error {`
- `crates/codemason-agent/src/session/loop_steps.rs:1147`: `let Some(event) = next_event else {`
- `crates/codemason-agent/src/session/loop_steps.rs:1283`: `StreamErrorAction::Retry => had_retryable_error = true,`
- `crates/codemason-agent/src/session/loop_steps.rs:1286`: `fatal_stream_error = Some(message);`

**Fix:** Break out of the inner stream loop when handle_stream_error returns Retry or Fatal (and at least for the synthesized stall error on KeepPartial), e.g. `StreamErrorAction::Retry => { had_retryable_error = true; self.flush_stream_buffer(..); break; }` and the same for Fatal.

### F004 Blocker: Concurrent first dispatches race in ensure_ready: one call's `rm -f` removes the other's new container, or its `run` hits a name conflict and records a sticky Failed state

`crates/codemason-agent/src/backend/container.rs:298` (high, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** The state lock is released after seeing Unprovisioned, and nothing serialises provisioning. The backend is one process-wide cached Arc, and tool calls in one step can run in parallel (join_all). Two calls in the first step (e.g. two parallel `read`s, or two sub-agents in the same project) both see Unprovisioned and both see no running container. Call A runs `rm -f` and then `run`, and sets Ready. Call B's `rm -f` then deletes A's freshly started container, killing A's in-flight exec. Or B's `run` fails with 'name already in use' and calls fail(), which overwrites Ready with Failed. Because Failed is sticky and the backend is cached for the life of the process, every later tool call in every session fails with a provisioning error, even though a container is running.

**Evidence:**

- `crates/codemason-agent/src/backend/container.rs:260`: `if let Ok(guard) = self.state.lock() {`
- `crates/codemason-agent/src/backend/container.rs:270`: `ProvisionState::Unprovisioned => {}`
- `crates/codemason-agent/src/backend/container.rs:298`: `if self.container_running(&bin).await && self.container_has_credentials(&bin).await {`
- `crates/codemason-agent/src/backend/container.rs:311`: `&["rm", "-f", &self.container],`
- `crates/codemason-agent/src/backend/container.rs:246`: `*guard = ProvisionState::Failed(message.clone());`
- `crates/codemason-agent/src/session/processor.rs:6013`: `futures::future::join_all(futures.into_iter().map(|slot| async move {`

**Fix:** Serialise provisioning with a tokio::sync::Mutex (or OnceCell/get_or_try_init) held across the whole check-rm-run sequence, and re-check the state after acquiring it.

### F005 Fix: Archive import turns every cron job into a 'repeat every N s, due now' job, dropping one-shot/start time and the enabled flag

`crates/codemason-agent/src/session/archive.rs:596` (medium, confidence 100, bugs, pre-existing, fix: manual)

**What goes wrong:** Export a session with a one-shot job (`at <ts>`, duration_secs None) or a disabled job, import with activate_cron. The one-shot becomes a job repeating every 300 s with next_due = now, so it fires immediately and then forever; a disabled job is re-created enabled (CronEvent::new sets enabled: true); a `from <ts> every <d>` job loses its start time. The exported schedule_form/start_at/enabled are deserialized but ignored.

**Evidence:**

- `crates/codemason-agent/src/session/archive.rs:596`: `let schedule = CronSchedule::repeat_now(cron_export.duration_secs.unwrap_or(300));`
- `crates/codemason-agent/src/session/archive.rs:603`: `chrono::Utc::now(),`
- `crates/codemason-agent/src/session/archive.rs:794`: `enabled: bool,`

**Fix:** Rebuild the schedule from schedule_form/start_at/duration_secs (or re-parse schedule_raw with parse_schedule), compute next_due from it, and copy enabled (and stateful) onto the CronEvent.

### F006 Fix: OnPermissionDenied hook never fires: case-sensitive match on lowercase 'permission denied' vs 'Permission denied' errors

`crates/codemason-agent/src/session/dispatch.rs:598` (medium, confidence 100, bugs, pre-existing, fix: auto)

**What goes wrong:** User denies a prompt (or a policy Deny rule matches). dispatch_tool_with_permissions returns 'Permission denied by user or policy' / 'Permission denied for one or more sub-commands'. The check at line 598 looks for lowercase 'permission denied', so a configured on_permission_denied hook never runs. Checkpoint denials ('checkpoint denied: ...') and guard denials built by ToolDispatchPipeline::denial also skip it. The same function at line 622 uses the capitalised spelling, showing the mismatch.

**Evidence:**

- `crates/codemason-agent/src/session/dispatch.rs:598`: `&& err_msg.contains("permission denied")`
- `crates/codemason-agent/src/session/processor.rs:518`: `Err(anyhow::anyhow!("Permission denied by user or policy"))`
- `crates/codemason-agent/src/session/processor.rs:430`: `"Permission denied for one or more sub-commands"`
- `crates/codemason-agent/src/session/dispatch.rs:622`: `.is_some_and(|e| e.contains("Permission denied") || e.contains("Blocked by hook"))`

**Fix:** Match case-insensitively (e.g. err_msg.to_lowercase().contains("permission denied")) or, better, carry a typed denial flag from the permission layer instead of matching text.

### F007 Fix: Goal-driven loop terminated as GoalAchieved is resurrected when a Stop hook continues the turn

`crates/codemason-agent/src/session/processor.rs:3617` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** A loop run (with no verify command) ends a step without a tool call. terminate_loop_inner removes the tracker, spec and interrupt flag, stops the removed copy and publishes LoopTerminated(completed). A Stop hook then returns findings, so the step returns Continue. state.loop_tracker is the turn's own unstopped copy, so the next run_step_gates passes is_stopped(), and begin_loop_step -> persist_loop_tracker inserts it back into active_loops. The loop is now active again, but active_loop_specs has been removed, so its tool-set, scope and checkpoint restrictions no longer apply. The next text-only end publishes a second LoopTerminated. If the turn instead ends through agent_complete, an agent switch or the step limit, nothing removes the entry, so loop_active() stays true and later plain chat turns pick up the stale tracker and its budget gates.

**Evidence:**

- `crates/codemason-agent/src/session/processor.rs:3617`: `self.terminate_loop_inner(`
- `crates/codemason-agent/src/session/processor.rs:3640`: `if !stop_guidance.is_empty() && state.stop_continuations < MAX_STOP_CONTINUATIONS {`
- `crates/codemason-agent/src/session/processor.rs:3652`: `return StepExit::Continue;`
- `crates/codemason-agent/src/session/processor.rs:1396`: `let mut tracker = self.active_loops.write().await.remove(session_id)?;`
- `crates/codemason-agent/src/session/processor.rs:3884`: `self.persist_loop_tracker(session_id, &tracker).await;`

**Fix:** After terminate_loop_inner in finish_text_only_step, set state.loop_tracker = None (or mark it stopped), so later steps of the same turn do not persist it back.

### F008 Fix: Restored loop-state files are orphaned: they keep the old event id while imported cron jobs get a new id and stateful=false

`crates/codemason-agent/src/session/archive.rs:629` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Loop state is stored at <data_dir>/loop-state/<event_id>.txt. Import restores `<old_id>.txt` but creates each cron event with a fresh UUID and never sets `stateful` (CronEvent::new defaults it to false), so no imported job ever reads the restored state; the feature (restore_loop_state, default true) is a no-op that only leaves stray files. If the importing instance still has the original job id, its live loop state is silently overwritten by the archive copy.

**Evidence:**

- `crates/codemason-agent/src/session/archive.rs:275`: `let source_file = loop_state_source.join(format!("{}.txt", cron_job.id));`
- `crates/codemason-agent/src/session/archive.rs:598`: `uuid::Uuid::new_v4().to_string(),`
- `crates/codemason-agent/src/session/archive.rs:629`: `let target_path = loop_state_target.join(file_name);`

**Fix:** Keep an old-id -> new-id map while importing cron jobs, set cron_event.stateful from the export, and write restored loop-state files under the new id (skip files with no matching imported job).

### F009 Fix: Loop restriction and destructive checkpoint are judged on the pre-hook input; a PreToolUse ModifiedInput is never re-checked

`crates/codemason-agent/src/session/dispatch.rs:233` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** In a loop run with checkpoints, the model calls Bash with `ls`; a PreToolUse hook returns ModifiedInput rewriting the command to one containing `rm -rf build`. checkpoint_forced was computed from the original `ls` (false) and the loop deny_reason (tool-set/scope/read-only) also saw only `ls`, so the modified destructive command reaches the permission layer with no forced checkpoint and no loop scope check. The reverse also holds: a hook that makes a call safe still gets a forced checkpoint prompt.

**Evidence:**

- `crates/codemason-agent/src/session/dispatch.rs:234`: `&& crate::session::permissions::is_destructive_tool(&tc.name, &input);`
- `crates/codemason-agent/src/session/dispatch.rs:240`: `if let Some(reason) = spec.deny_reason(&tc.name, &input) {`
- `crates/codemason-agent/src/session/dispatch.rs:356`: `crate::hooks::PreToolUseResult::ModifiedInput { input } => input,`
- `crates/codemason-agent/src/session/dispatch.rs:486`: `checkpoint_forced,`

**Fix:** Compute checkpoint_forced and run spec.deny_reason on tool_input after the hook stage (or re-run both when the hook returned ModifiedInput).

### F010 Fix: Diverted wait_agents batches are named by millisecond timestamp; two oversized results converted in the same ms overwrite each other

`crates/codemason-agent/src/session/history.rs:630` (medium, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** A session history holds two wait_agents results over 32,000 chars. On a full rebuild (cache miss after restart/compaction/new turn), history_to_chat_messages converts both in a tight synchronous loop, very likely within the same millisecond. Both get `wait-batch-<ts>.md`; the second write renames over the first. The first result's index tells the model to read a file that now holds the other batch, so the first batch's sub-agent findings are lost from disk. Each full rebuild also writes a fresh copy of every oversized batch (files accumulate in log/subagents).

**Evidence:**

- `crates/codemason-agent/src/session/history.rs:628`: `.map(|d| d.as_millis())`
- `crates/codemason-agent/src/session/history.rs:630`: `let file = dir.join(format!("wait-batch-{ts}.md"));`
- `crates/codemason-agent/src/session/history.rs:524`: `let batch_path = persist_exempt_batch(content);`
- `crates/codemason-agent/src/session/loop_steps.rs:880`: `None => Arc::new(history_to_chat_messages(&history).await),`

**Fix:** Make the name unique (append a counter/UUID or a content hash; a content hash also makes repeated rebuilds idempotent and stops the file accumulation).

### F011 Fix: Readiness (and so auto-merge) trusts list reads that silently stop at MAX_PAGES: GitLab discussions and GitHub CI lists

`crates/codemason-agent/src/autofix.rs:986` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** gitlab_list returns the first MAX_PAGES (10 x 100) pages as if complete when x-next-page is still set. A merge request with more than 1000 discussions whose unresolved resolvable thread sits past page 10 yields unresolved_resolvable == 0, so ready is true, the ready notice says 'no unresolved review threads' and auto_merge merges it. The GitHub path uses github_list_complete for reviews/inline comments to fail closed, but github_ci reads check-runs, check-suites and statuses with github_list, which drops the completeness flag: a failed or in-flight check on an unread page leaves ci_failed false and ci_in_flight 0, so the request is reported ready. The module docs promise readiness is never claimed from an unread page.

**Evidence:**

- `crates/codemason-agent/src/autofix.rs:986`: `    for _ in 0..MAX_PAGES {`
- `crates/codemason-agent/src/autofix.rs:998`: `    Ok(all)`
- `crates/codemason-agent/src/autofix.rs:1587`: `    let ready = forge_mergeable && !conflicted && ci_succeeded && unresolved_resolvable == 0;`
- `crates/codemason-agent/src/autofix.rs:1223`: `    let runs = github_list(`
- `crates/codemason-agent/src/project/requests.rs:520`: `    Ok(github_list_complete(client, path, key).await?.0)`

**Fix:** Make gitlab_list return (items, complete) like github_list_complete and use github_list_complete in github_ci; AND the completeness flags into `ready` (fail closed) and set not_ready_reason when a list was truncated.

### F012 Fix: Remote SSE relay decodes each network chunk with from_utf8_lossy, so a multi-byte character split across chunks becomes U+FFFD

`crates/codemason-agent/src/backend/remote.rs:772` (medium, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** bytes_stream yields arbitrary byte chunks (TCP/HTTP chunk boundaries). When a non-ASCII character in a text_delta, tool_result or question (accents, CJK, emoji, box-drawing) straddles two chunks, each half is decoded on its own. Both halves become replacement characters. The relayed assistant text (outcome.text), tool output and SSE JSON are corrupted. If the split falls inside a JSON string escape boundary, it can also turn the frame into `malformed:<name>`, which drops that update's content.

**Evidence:**

- `crates/codemason-agent/src/backend/remote.rs:733`: `let mut stream = Box::pin(response.bytes_stream());`
- `crates/codemason-agent/src/backend/remote.rs:772`: `buffer.push_str(&String::from_utf8_lossy(&bytes));`

**Fix:** Accumulate raw bytes in a Vec<u8> and find frame boundaries on bytes; decode each complete frame with from_utf8 (or keep the incomplete trailing UTF-8 sequence for the next chunk).

### F013 Fix: Container `append_to_file` and `rm` scripts end with an unconditional echo, so a failed append/remove is reported as success

`crates/codemason-agent/src/backend/container.rs:684` (medium, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** Append to a path whose parent cannot be created, or that is a directory, or that is read-only. The same happens for an `rm` that fails (e.g. permission denied). The redirect or rm fails, but the trailing `; echo` exits 0 and prints to stdout. file_output sees success and a non-empty stdout, so it returns 'appended to ...'/'removed ...' and drops the stderr error. The model is told the write or delete happened when it did not (unlike `Write`, which uses `&&`).

**Evidence:**

- `crates/codemason-agent/src/backend/container.rs:684`: `"f={path}; mkdir -p \"$(dirname \"$f\")\"; printf '%s' {payload} | base64 -d >> \"$f\"; echo \"appended to $f\"",`
- `crates/codemason-agent/src/backend/container.rs:696`: `"f={path}; if [ -d \"$f\" ] && [ ! -L \"$f\" ]; then echo \"Error: $f is a directory\"; exit 1; fi; rm -f \"$f\"; echo \"removed $f\"",`
- `crates/codemason-agent/src/backend/container.rs:856`: `let body = if stdout.trim().is_empty() {`
- `crates/codemason-agent/src/backend/container.rs:865`: `if !output.status.success() {`

**Fix:** Chain with `&&` (e.g. `... >> "$f" && echo "appended to $f"`, `rm -f "$f" && echo "removed $f"`) so the shell's exit status reflects the failure.

### F014 Fix: ACP and remote turns return an empty assistant Message, so sub-agent/skill callers get an empty result

`crates/codemason-agent/src/session/acp_dispatch.rs:189` (medium, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** A sub-agent task, forked skill or any process_message caller whose agent is bound to an ACP agent (or whose session config selects the remote backend) gets a fresh empty Message instead of the persisted assistant reply. The local loop returns the saved assistant message with its text; these two paths discard outcome.text, so the parent agent receives an empty task result although the external agent answered.

**Evidence:**

- `crates/codemason-agent/src/session/acp_dispatch.rs:189`: `                Ok(Message::new(session_id, Role::Assistant, Vec::new()))`
- `crates/codemason-agent/src/session/remote_dispatch.rs:275`: `                Ok(Message::new(session_id, Role::Assistant, Vec::new()))`
- `crates/codemason-agent/src/task/mod.rs:2300`: `        Ok(response_msg.text_content())`
- `crates/codemason-agent/src/skill/invoke.rs:271`: `    let response_text = response_msg.text_content();`

**Fix:** Return the persisted assistant message (assistant_msg with the relayed text and the placeholder id) instead of a new empty Message, in both process_acp_turn and process_remote_turn.

### F015 Fix: Loop read-only check denies reading bash commands that redirect output (e.g. `grep x tests/a.rs > /dev/null`)

`crates/codemason-agent/src/session/loop_state.rs:667` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Loop with read_only ["tests/**"]; model runs `grep foo tests/test_a.rs > /dev/null` or `cat tests/x.rs 2>/dev/null`. bash_sub_command_is_write returns true only because of '>', and then every path token of the sub-command (including the read argument tests/test_a.rs) is checked against read-only globs, so the read is denied as a 'constraint violation'. The bash_redirection_target doc says exactly this case must not happen.

**Evidence:**

- `crates/codemason-agent/src/session/loop_state.rs:585`: `    sub_command.contains('>')`
- `crates/codemason-agent/src/session/loop_state.rs:667`: `                    let targets: Vec<String> = if bash_sub_command_is_write(&sub_command) {`
- `crates/codemason-agent/src/session/loop_state.rs:668`: `                        bash_path_tokens(&sub_command)`

**Fix:** When the sub-command is a write only by redirection (name not in BASH_WRITE_COMMANDS and not sed -i), check only bash_redirection_target, not all path tokens.

### F016 Fix: Loop scope check treats redirection tokens like `2>/dev/null` and `/dev/null` as file paths, denying ordinary bash commands

`crates/codemason-agent/src/session/loop_state.rs:536` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Loop with scope ["src/**"]; model runs `cargo test 2>/dev/null` or `ls src/ > /dev/null`. bash_path_tokens keeps `2>/dev/null` / `/dev/null` (contains '/', no '=', no '://'), the scope check finds no match and returns a scope violation, so any command discarding output is refused.

**Evidence:**

- `crates/codemason-agent/src/session/loop_state.rs:536`: `        .filter(|token| token.contains('/') || token.starts_with('~'))`
- `crates/codemason-agent/src/session/loop_state.rs:697`: `                if !matchers.iter().any(|m| m.is_match(path)) {`

**Fix:** Strip redirection operators (`>`, `>>`, `2>`, `&>`) from tokens and exempt /dev/null (or redirection targets) from the scope check.

### F017 Fix: Loop read-only constraint is not enforced for bash write commands on bare filenames (`rm Cargo.toml`)

`crates/codemason-agent/src/session/loop_state.rs:536` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Loop with read_only ["Cargo.toml"] or ["*.lock"]; model runs `rm Cargo.lock`, `mv Cargo.toml x`, or `sed -i s/a/b/ Cargo.toml`. The write command is detected, but its target has no '/', so bash_path_tokens drops it and the protected file is modified; the equivalent Write/Edit call would be denied.

**Evidence:**

- `crates/codemason-agent/src/session/loop_state.rs:522`: `/// read-only checks. Only tokens containing a '/' (or '~') are considered`
- `crates/codemason-agent/src/session/loop_state.rs:536`: `        .filter(|token| token.contains('/') || token.starts_with('~'))`

**Fix:** For sub-commands that bash_sub_command_is_write via a BASH_WRITE_COMMANDS name or sed -i, treat all non-flag argument tokens as candidate paths for the read-only check.

### F018 Fix: Backup path built with with_extension collides for files sharing a stem, so rollback restores the wrong file's content

`crates/codemason-agent/src/file_ops/mod.rs:257` (medium, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** A batch edits src/foo.rs and src/foo.toml (or src/foo and src/foo.rs). with_extension replaces the extension, so both tasks write their backup to src/foo.codemason_backup concurrently; the last writer wins. If any other edit in the batch conflicts or errors, rollback renames that single backup over each applied file: one file gets the other file's original content (silent data loss), and the second rename then fails because the backup is gone, leaving that file with the new content while applied is cleared and reported as not applied.

**Evidence:**

- `crates/codemason-agent/src/file_ops/mod.rs:257`: `let backup = path.with_extension("codemason_backup");`
- `crates/codemason-agent/src/file_ops/mod.rs:276`: `tokio::fs::write(&backup, cur.as_bytes()).await?;`
- `crates/codemason-agent/src/file_ops/mod.rs:327`: `let backup = p.with_extension("codemason_backup");`
- `crates/codemason-agent/src/file_ops/mod.rs:329`: `if let Err(e) = tokio::fs::rename(&backup, &p).await {`

**Fix:** Derive the backup name by appending to the full file name (e.g. path.with_file_name(format!("{}.codemason_backup", file_name))) or keep a per-edit unique backup path (Uuid) in memory and use it in rollback.

### F019 Fix: Backup write failure aborts commit_all with Err before rollback, leaving other files already written

`crates/codemason-agent/src/file_ops/mod.rs:276` (medium, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** In a multi-file batch, one task cannot write its backup (read-only directory, disk full). The `?` turns that into Ok(Err) for the task; the join loop returns Err immediately. Files committed by earlier/sibling tasks keep their new content (remaining JoinHandles are dropped, not cancelled, so they keep writing), the rollback block at line 323 never runs, and the caller only sees an error, so the batch is partially applied with no record of which files changed. Every other failure in the task is reported as Ok((path, None, Some(err))) and rolled back; this one path is not.

**Evidence:**

- `crates/codemason-agent/src/file_ops/mod.rs:276`: `tokio::fs::write(&backup, cur.as_bytes()).await?;`
- `crates/codemason-agent/src/file_ops/mod.rs:317`: `Ok(Err(e)) => return Err(e).context("commit task failed"),`

**Fix:** Map the backup write error to the same per-file error tuple as the other branches: `if let Err(e) = tokio::fs::write(&backup, cur.as_bytes()).await { return Ok((path.clone(), None, Some((path, anyhow::Error::new(e))))); }`.

### F020 Consider: split_bash_command splits the `&` in redirections (2>&1, &>), producing bogus sub-commands such as `1`

`crates/codemason-agent/src/session/permissions.rs:235` (low, confidence 100, bugs, pre-existing, fix: auto)

**What goes wrong:** `cargo build 2>&1 | tail -5` splits into [`cargo build 2>`, `1`, `tail -5`]. The permission loop then prompts separately for a command named `1` (and an Always answer records a grant for resource `1`); the prompt text no longer matches what the user ran.

**Evidence:**

- `crates/codemason-agent/src/session/permissions.rs:229`: `'&' | '|' | ';' if !in_single_quote && !in_double_quote && substitution_depth == 0 => {`
- `crates/codemason-agent/src/session/permissions.rs:235`: `if (c == '&' || c == '|') && chars.peek() == Some(&c) {`

**Fix:** Do not treat `&` as a separator when the previous char is `>` or `<` or the next char is `>` (redirection forms `>&`, `<&`, `&>`).

### F021 Consider: Mixed-case LaTeX markers can never match the lowercased scan text

`crates/codemason-llm/src/providers/router_classifier.rs:804` (low, confidence 100, bugs, pre-existing, fix: auto)

**What goes wrong:** A prompt containing \Rightarrow or \Leftrightarrow is lowercased to \rightarrow before matching, so these two markers never count and the mathematical-complexity score is understated.

**Evidence:**

- `crates/codemason-llm/src/providers/router_classifier.rs:804`: `"\\Rightarrow",`
- `crates/codemason-llm/src/providers/router_classifier.rs:805`: `"\\Leftrightarrow",`
- `crates/codemason-llm/src/providers/router_classifier.rs:185`: `let lower_prompt_scan = scan_prefix(prompt).to_lowercase();`

**Fix:** Lowercase the markers ("\\rightarrow", "\\leftrightarrow").

### F022 Consider: create_tarball never finishes the GzEncoder explicitly, so gzip trailer write errors are swallowed and a truncated archive is reported as success

`crates/codemason-agent/src/session/archive.rs:874` (low, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** Builder::finish only writes the tar end blocks into the encoder; the buffered deflate data and gzip CRC trailer are written when the GzEncoder is dropped, and Drop ignores errors. On a full disk or I/O error during that final flush, export_session_archive returns Ok(path) for a corrupt archive that later fails to import.

**Evidence:**

- `crates/codemason-agent/src/session/archive.rs:851`: `let encoder = GzEncoder::new(file, Compression::default());`
- `crates/codemason-agent/src/session/archive.rs:874`: `tar.finish()?;`

**Fix:** `let encoder = tar.into_inner()?; let file = encoder.finish()?; file.sync_all()?;`

### F023 Consider: ACP ToolCall with terminal status publishes ToolCallEnd with empty call_id and tool

`crates/codemason-agent/src/session/acp_dispatch.rs:66` (low, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** An ACP agent reports a tool_call whose status is already completed/failed. ToolCallStart is published with the real tool_call_id, but the matching ToolCallEnd carries an empty call_id, so a UI that pairs start/end by call id never closes the call (spinner stays running, the failure is attributed to no call).

**Evidence:**

- `crates/codemason-agent/src/session/acp_dispatch.rs:63`: `            if status == "completed" || status == "failed" {`
- `crates/codemason-agent/src/session/acp_dispatch.rs:66`: `                    call_id: String::new(),`
- `crates/codemason-agent/src/session/acp_dispatch.rs:67`: `                    tool: String::new(),`

**Fix:** Use tool_call_id.clone() and title.clone() for the ToolCallEnd (clone before moving them into ToolCallStart).

### F024 Consider: ACP ToolCallUpdate with a non-terminal status (pending/in_progress) ends the tool call early

`crates/codemason-agent/src/session/acp_dispatch.rs:78` (low, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** ACP agents send tool_call_update with status "in_progress" while a tool runs, then "completed". Every update with any status publishes ToolCallEnd, so the call is shown finished (success) while still running, and a second ToolCallEnd follows on completion. The ToolCall arm only ends on completed/failed; this arm lacks that guard.

**Evidence:**

- `crates/codemason-agent/src/session/acp_dispatch.rs:78`: `            if let Some(status) = status {`
- `crates/codemason-agent/src/session/acp_dispatch.rs:79`: `                bus.publish(Event::ToolCallEnd {`

**Fix:** Publish ToolCallEnd only when status is "completed" or "failed", matching the ToolCall arm.

### F025 Consider: Loop change summary reports every pre-existing file over 2 MiB as 'created'

`crates/codemason-agent/src/session/loop_capture.rs:302` (low, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Workspace holds an untouched 5 MiB asset. The capture skips it (size filter) but the post-loop walk (workspace_files, no size filter) includes it, so it is counted as created and listed in Event::LoopChangeSummary on every loop run; the same happens for files unreadable at capture time. The user sees changes the loop never made before deciding on rollback.

**Evidence:**

- `crates/codemason-agent/src/session/loop_capture.rs:195`: `                    .is_ok_and(|m| m.is_file() && m.len() <= MAX_CAPTURED_FILE_BYTES)`
- `crates/codemason-agent/src/session/loop_capture.rs:266`: `    let current: HashSet<PathBuf> = workspace_files(dir).into_iter().collect();`
- `crates/codemason-agent/src/session/loop_capture.rs:302`: `        if !snapshot.files.contains_key(&path) {`

**Fix:** Record the skipped (oversized/unreadable) paths in the capture, or apply the same size filter to `current` before computing created files.

### F026 Consider: Successful commit leaves .codemason_backup files behind; a stale backup is later used for rollback

`crates/codemason-agent/src/file_ops/mod.rs:328` (low, confidence 75, bugs, pre-existing, location not found: verify, fix: manual)

**What goes wrong:** Every non-dry-run commit writes <stem>.codemason_backup next to each edited file and never deletes it, littering the user's tree. In a later batch where the file was removed between staging and commit (path.exists() false, so no fresh backup is written), a failure elsewhere triggers rollback, which finds the stale backup from the earlier run and renames old content into place instead of removing the newly written file.

**Evidence:**

- `crates/codemason-agent/src/file_ops/mod.rs:297`: `// successful write`
- `crates/codemason-agent/src/file_ops/mod.rs:328`: `if tokio::fs::metadata(&backup).await.is_ok() {`

**Fix:** Remove the backups after a fully successful commit, and track in memory which tasks actually wrote a backup this run instead of probing the filesystem in rollback.

### F027 Consider: commit_all / apply_batch_edits hang forever when concurrency is 0

`crates/codemason-agent/src/file_ops/mod.rs:238` (low, confidence 75, bugs, pre-existing, fix: auto)

**What goes wrong:** apply_batch_edits(pairs, 0, false) with at least one pair: a zero-permit semaphore that is never closed makes acquire_owned() await forever, so the call never returns. ConcurrentFileReader clamps its limit with .max(1); commit_all does not.

**Evidence:**

- `crates/codemason-agent/src/file_ops/mod.rs:238`: `let sem = Arc::new(Semaphore::new(concurrency_limit));`
- `crates/codemason-agent/src/file_ops/mod.rs:81`: `self.concurrency = n.max(1);`

**Fix:** Use Semaphore::new(concurrency_limit.max(1)).

### F028 Consider: Router context-dependency dimension always fires because history_text includes the current prompt

`crates/codemason-llm/src/providers/router_client.rs:205` (low, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** history_text joins the text of every message in request.messages, including the last user message that is also passed as `prompt`. For any non-empty prompt (even the first message of a fresh conversation) lower_history is non-empty, so context_dependency gets +0.15, exceeds MIN_SIGNAL 0.05, counts as an active dimension and shifts the sparse-weighted composite and density boost. Prior-conversation context is never actually distinguished from 'no history'.

**Evidence:**

- `crates/codemason-llm/src/providers/router_client.rs:205`: `let history_text = request`
- `crates/codemason-llm/src/providers/router_client.rs:219`: `.join(" ");`
- `crates/codemason-llm/src/providers/router_client.rs:239`: `let result = self.classify_prompt(&prompt, Some(&history_text), &attachments);`
- `crates/codemason-llm/src/providers/router_classifier.rs:537`: `let history_factor = if lower_history.is_empty() { 0.0 } else { 0.15 };`

**Fix:** Build history_text from the messages before the last user message only (e.g. take messages up to the index of the last user message), and pass None when that slice has no text.

### F029 Consider: Tier fallback interleaves lower tiers before higher ones, contrary to the documented 'higher first, then lower' order

`crates/codemason-llm/src/providers/router_client.rs:681` (low, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** Prompt classified MEDIUM, MEDIUM and COMPLEX tiers empty, SIMPLE and REASONING configured. Candidate order is COMPLEX, SIMPLE, REASONING (offset 1 pushes idx+1 then idx-1), so the request is routed to the SIMPLE model instead of the higher REASONING model the doc comments (lines 282, 666) promise.

**Evidence:**

- `crates/codemason-llm/src/providers/router_client.rs:678`: `// Build candidate tier order: higher tiers first, then lower tiers,`
- `crates/codemason-llm/src/providers/router_client.rs:681`: `for offset in 1..tiers.len() {`
- `crates/codemason-llm/src/providers/router_client.rs:685`: `if requested_idx >= offset {`

**Fix:** Push all higher tiers (requested_idx+1..len) first, then lower tiers in descending order (0..requested_idx reversed); or update the doc if nearest-tier interleaving is intended.

### F030 Consider: Profile 'region' in the credentials file overrides AWS_BEDROCK_REGION / AWS_REGION env vars

`crates/codemason-llm/src/providers/bedrock_credentials.rs:203` (low, confidence 75, bugs, pre-existing, fix: manual)

**What goes wrong:** AWS_BEDROCK_REGION=eu-west-1 is set and the selected profile has region = us-east-1. resolve_region returns eu-west-1, but creds_from_profile replaces it with the profile's us-east-1, so requests are signed for and sent to the wrong region despite the documented env-first precedence.

**Evidence:**

- `crates/codemason-llm/src/providers/bedrock_credentials.rs:61`: `/// 1. 'AWS_BEDROCK_REGION' environment variable (Bedrock-specific override, FR-006)`
- `crates/codemason-llm/src/providers/bedrock_credentials.rs:207`: `.unwrap_or(default_region)`

**Fix:** Only use the profile region when no env region (AWS_BEDROCK_REGION/AWS_REGION) is set, e.g. pass a flag or resolve env region first and let profile override only options/default.

## Needs validation

### F031 Question: Security-analyzer client is cached under the main LLM client cache key but built without base_url or provider options, and possibly with an empty key

`crates/codemason-agent/src/session/processor.rs:4850` (medium, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** prepare_client (loop_steps.rs:288) caches the main turn client under the same "provider/model" key, built with the resolved base_url (for example the Azure endpoint) and cfg.provider_client_options. When the analyzer creates the client first, it uses base_url None, a minimal option map and, on a key-resolution failure, an empty API key. That happens when its security_analyzer.model override names a model the session later switches to, or after the 8-entry cache evicted the main entry. The analyzer's client is then cached, and later main turns for that provider/model reuse it: requests go to the default endpoint or carry no key, and keep failing until restart.

**Evidence:**

- `crates/codemason-agent/src/session/processor.rs:4846`: `String::new()`
- `crates/codemason-agent/src/session/processor.rs:4850`: `let cache_key = format!("{provider_id}/{model_id}");`
- `crates/codemason-agent/src/session/processor.rs:4859`: `match provider.create_client(&api_key, None, &options).await {`
- `crates/codemason-agent/src/session/processor.rs:4869`: `cache.insert(cache_key, arc.clone());`

**Fix:** Use a distinct cache key for analyzer clients (for example prefix "analyzer:"), or do not cache a client built with an empty key or without the resolved base_url and options.

**Blocked on:** Confirm whether any provider's create_client output depends on base_url or options for the analyzer's provider/model, and whether the analyzer can run before prepare_client caches that key (override model, or eviction).

### F032 Question: GitHub readiness is the absence of CI failure, so a just-pushed commit with no check suite yet can be reported ready and auto-merged

`crates/codemason-agent/src/autofix.rs:1170` (medium, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** In a repository without required status checks (mergeable_state 'clean' does not wait for CI), a poll that lands after GitHub has computed mergeable for a new head commit but before Actions has created its check suite sees zero runs, zero suites and zero statuses: ci_in_flight == 0 and ci_failed false, so ready is true and auto_merge merges a commit no CI has run on. The GitLab path deliberately requires positive evidence (a successful pipeline for the head commit); the GitHub path does not, despite the module doc stating 'CI has to be a positive result for that commit rather than the absence of a failure'.

**Evidence:**

- `crates/codemason-agent/src/autofix.rs:1173`: `        && ci_in_flight == 0`
- `crates/codemason-agent/src/autofix.rs:1091`: `    let forge_mergeable = pull["mergeable"] == Value::Bool(true)`
- `crates/codemason-agent/src/autofix.rs:1500`: `    let ci_succeeded = pipeline_for_head && pipeline_status == "success";`

**Fix:** Require at least one completed check run, suite or status for the head commit (or that the repository has no workflows/required checks) before reporting ready on GitHub; otherwise set not_ready_reason.

**Blocked on:** Confirm the timing on GitHub: whether mergeable/mergeable_state 'clean' can be reported for a new head SHA before the push-triggered check suites exist (repos without branch protection), and whether repos with no CI at all are intended to be reported ready.

### F033 Question: Provisioning failure is sticky in a process-wide cached backend, so a transient or since-fixed failure blocks the container backend until restart

`crates/codemason-agent/src/backend/container.rs:263` (medium, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** Failed has no exit transition, and the ContainerBackend lives in a process-wide cache that is never evicted. Any one failure leaves the container backend unusable until the process restarts: an image pull that timed out after 300s, a podman service not yet started, a missing credential the user then adds through /auth, or the 'name in use' error from the race above. This holds across every session in the process. The runtime path is also resolved once at construction, so installing podman later does not help.

**Evidence:**

- `crates/codemason-agent/src/backend/container.rs:263`: `ProvisionState::Failed(message) => {`
- `crates/codemason-agent/src/backend/container.rs:171`: `let runtime_path = which(runtime.binary());`
- `crates/codemason-agent/src/backend/mod.rs:384`: `guard.entry(key.to_string()).or_insert_with(build).clone()`

**Fix:** Store a retry-after timestamp or allow Failed -> Unprovisioned on the next dispatch for transient causes, or evict the cache entry on failure.

**Blocked on:** The comment on ProvisionState::Failed says the replay is deliberate ('so the failure is stable'). Needs an owner decision on whether a permanent, process-lifetime failure is the intended behaviour.

### F034 Question: Bedrock credential chain skips the 'default' profile when AWS_PROFILE and the profile option are unset

`crates/codemason-llm/src/providers/bedrock_credentials.rs:84` (medium, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** User has only a [default] section in ~/.aws/credentials (the standard AWS setup) and no AWS_PROFILE/env keys. profile_name is None, the profile branch is skipped, and resolve_aws_credentials bails with 'No AWS credentials found', although the module doc claims the 'standard provider chain', which falls back to the 'default' profile.

**Evidence:**

- `crates/codemason-llm/src/providers/bedrock_credentials.rs:89`: `.or_else(|| codemason_config::credential_env::read_config_env("AWS_PROFILE"));`
- `crates/codemason-llm/src/providers/bedrock_credentials.rs:91`: `if let Some(profile) = profile_name`

**Fix:** Default profile_name to "default" when neither the option nor AWS_PROFILE is set.

**Blocked on:** Confirm whether omitting the implicit 'default' profile is an intentional product decision (spec FR-001/FR-002 of BedrockAWS).

### F035 Question: Bash timeout in the container backend kills only the local `podman exec` client; the command keeps running inside the sandbox and the call returns an error instead of a timed-out Bash result

`crates/codemason-agent/src/backend/container.rs:490` (low, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** Run Bash with a runaway command (e.g. an infinite loop or `tail -f`) and timeout N. After N seconds the timeout drops the future, and kill_on_drop SIGKILLs the host-side `podman/docker exec` process. The process tree inside the container is not signalled and keeps running for the rest of the long-lived sandbox's life, accumulating CPU and memory with each timeout. The caller gets an anyhow error ('timed out after Ns'), so the 'Command timed out ... and was killed' branch in bash_output never runs for a timeout and partial output is lost.

**Evidence:**

- `crates/codemason-agent/src/backend/container.rs:486`: `.kill_on_drop(true);`
- `crates/codemason-agent/src/backend/container.rs:490`: `match tokio::time::timeout(timeout, child.wait_with_output()).await {`
- `crates/codemason-agent/src/backend/container.rs:609`: `if !output.status.success() && output.status.code().is_none() {`

**Fix:** Wrap the in-container command with `timeout <secs>` (coreutils/busybox) inside the script, or exec with a known PID file and `kill` it via a second exec on timeout.

**Blocked on:** Confirm with podman/docker that SIGKILL of the exec client leaves the in-container process running (expected for docker exec without -t; podman behaviour varies by conmon version).

### F036 Question: cached_chat_messages_for_version records the new version before the rebuilt transcript is stored, so an interrupted rebuild leaves a stale transcript marked current

`crates/codemason-agent/src/session/cache.rs:680` (low, confidence 50, bugs, pre-existing, fix: auto)

**What goes wrong:** Step sees history version V2 (cache holds V1 transcript): miss sets last_history_version=V2 but keeps the V1 messages. If the full rebuild in build_turn_chat_messages (history_to_chat_messages(...).await) is dropped (turn task aborted) before store_chat_messages, the next call with the same V2 history returns the V1 transcript, so the LLM request misses the newest messages. The append path is safe because it mem::takes the cache.

**Evidence:**

- `crates/codemason-agent/src/session/cache.rs:677`: `        if self.last_history_version == history_version && !self.cached_chat_messages.is_empty() {`
- `crates/codemason-agent/src/session/cache.rs:680`: `            self.last_history_version = history_version;`

**Fix:** Do not update last_history_version on a miss; set it in store_chat_messages (pass the version in) so the version and transcript change together.

**Blocked on:** Confirm a path where build_turn_chat_messages can be cancelled mid-rebuild and the same history version is then rebuilt (e.g. a Continue/resume that adds no new message).

### F037 Question: Downstream client cache keeps the API key/base URL captured at first creation

`crates/codemason-llm/src/providers/router_client.rs:406` (low, confidence 50, bugs, pre-existing, fix: manual)

**What goes wrong:** api_key and base_url are re-resolved on every call (lines 395-396) but ignored once a client is cached, so after the user rotates a key via `codemason auth` or changes the base-URL env var, the RouterClient keeps using the old credential until it is recreated; requests keep failing with 401.

**Evidence:**

- `crates/codemason-llm/src/providers/router_client.rs:406`: `let cache_key = format!("{}:{}", entry.provider_id, entry.model);`
- `crates/codemason-llm/src/providers/router_client.rs:413`: `Some(client) => client,`

**Fix:** Include a fingerprint of api_key and base_url in the cache key, or skip resolution and document that the client is pinned.

**Blocked on:** Depends on RouterClient lifetime (created per RouterProvider::create_client); confirm whether a session keeps one RouterClient across a key change.
