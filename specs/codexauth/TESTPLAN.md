---
status: draft
---
# Manual Test Plan: OpenAI Account (ChatGPT) Login Provider

**Spec:** [SPEC.md](SPEC.md)

The plan is executed by a person at the codemason desktop GUI (or `cdmn run`
where a case says so) with a real ChatGPT account. Nothing here is automated.

## Prerequisites

1. A ChatGPT account (free or paid) that you can sign in to in a browser, and
   that has access to at least one Codex model.
2. `cdmn` built from the branch carrying the `openai_account` provider, and a
   writable codemason config directory (`~/.config/codemason/`) and storage
   database on the machine.
3. A **clean starting state**: no `provider_auth` row for `openai_account` and no
   `provider_openai_account_disabled` setting. If you have signed in before, run
   the sign-out case TC-005 first.
4. A terminal open on the codemason log file so you can read the structured log
   lines as the cases run (`~/.config/codemason/` or the log pane in the GUI).
5. A scratch project folder to open, e.g. `~/Projects/codexauth-scratch`, with
   one text file in it.
6. For TC-007 only: a Codex CLI install whose `~/.codex/auth.json` has
   `"auth_mode": "chatgpt"` and a `tokens` object. Take a copy of the file
   before the case so you can compare it afterwards (e.g.
   `cp ~/.codex/auth.json ~/auth.json.before`).
7. No proxy, VPN or firewall rule that blocks `auth.openai.com` or
   `chatgpt.com`.

## Test Cases

### TC-001 - Start codemason and see the provider in the picker

**Preconditions:** Prerequisites 1-5. No stored `openai_account` credential.

**Steps:**

1. Start the GUI: `cdmn` in the scratch project folder.
2. Click the prompt field at the bottom of the transcript page (the caret
   appears where you clicked).
3. Type `/provider` and press `Enter`.
4. In the "Select provider" dialog, press `Down` until `OpenAI Account (ChatGPT)`
   is highlighted. It is the entry immediately below `OpenAI (GPT)`.
5. Do **not** press `Enter` yet; read the highlighted row.

**Test data:** The typed command `/provider`; no dialog field is filled in.

**Expected results:**

1. A dialog titled "Select provider" opens with the hint line
   `Up/Down move  Enter continue  Esc cancel`.
2. The list contains `OpenAI Account (ChatGPT)` directly after `OpenAI (GPT)`.
3. Pressing `Down` past the last entry wraps to the first, and `Up` wraps back.
4. `Esc` closes the dialog and changes nothing in the transcript.

### TC-002 - Sign in with an OpenAI account through the device code (GUI)

**Preconditions:** Prerequisite 3 (clean state). A browser available on the same
machine or on a phone.

**Steps:**

1. In the prompt field type `/provider` and press `Enter`.
2. Press `Down` until `OpenAI Account (ChatGPT)` is highlighted, then press
   `Enter`.
3. Read the dialog: it is titled "OpenAI account sign in", shows a line
   `Open https://auth.openai.com/codex/device` and a line
   `and enter the code <CODE>`, and has buttons `Copy code` and `Cancel` with the
   hint `c copy code  Esc cancel`.
4. Press `c` to copy the code. Paste it into a scratch text editor and compare it
   with the code shown in the dialog; they must be identical.
5. In your browser open `https://auth.openai.com/codex/device`, enter the copied
   code, sign in with your ChatGPT account if asked, and approve the request.
6. Return to codemason and wait for the dialog to change.

**Test data:** The 8-character device code shown in the dialog (e.g. pattern
`XXXX-XXXX`); your ChatGPT account credentials in the browser (not entered into
codemason).

**Expected results:**

1. The dialog in step 3 shows both the URL and the code, and no network call is
   made by codemason to a localhost port (the machine binds no listening socket
   during the flow).
2. Within a few seconds of approving in the browser, the dialog changes to the
   "Select model" picker for `openai_account`.
3. The log carries one line for the flow starting, one for the token exchange
   and one for the credential being stored. No line, transcript entry or dialog
   shows the access token, the refresh token, the id token, the device
   authorization id or the code after the flow ends.
4. The picker lists at least one model; the models shown match the list on the
   ChatGPT Codex models endpoint for your account (visible models only), with the
   account's priority order.
5. Choosing a model with `Enter` moves to the "Provider configured" dialog, and
   pressing any key closes it. The status bar shows
   `OpenAI Account (ChatGPT) / <model>`.

### TC-003 - Run a turn with the signed-in account

**Preconditions:** TC-002 completed, so a credential is stored and a model of
`openai_account` is selected. The scratch project is open.

**Steps:**

1. Click the prompt field, type `Read notes.txt and tell me its first line in
   one sentence.` and press `Enter`.
2. Watch the transcript while the answer streams.
3. Wait for the turn to finish.

**Test data:** The prompt `Read notes.txt and tell me its first line in one
sentence.`; `notes.txt` contains the single line `codexauth manual test file`.

**Expected results:**

1. The answer streams into the transcript in more than one chunk rather than
   appearing all at once.
2. The answer names the first line of `notes.txt`.
3. The tool call that reads the file appears as a tool row with its JSON
   arguments.
4. The transcript and the log contain no `Bearer`, no token value and no
   `[REDACTED]` string that replaces text the user typed.
5. No error names `/provider` or `openai_account` during a successful turn.

### TC-004 - The token refreshes instead of asking for a sign-in

**Preconditions:** TC-002 completed. Note the current time.

**Steps:**

1. Close the GUI (quit the window).
2. Wait past the access token's lifetime: at least 75 minutes, and in any case
   longer than the `expires_at` recorded for the credential.
3. Start the GUI again with `cdmn` in the same project folder.
4. Send the prompt `Say hello.` and wait for the answer.

**Test data:** The prompt `Say hello.`

**Expected results:**

1. codemason does not ask you to sign in again and does not show a device code.
2. The log shows exactly one refresh call to the token endpoint before the turn
   is sent, and the answer streams normally.
3. The stored credential was rewritten (the new `expires_at` is later than the
   old one).
4. If the refresh is made to fail (for example by disabling networking for the
   token host only), the turn ends with an error naming `/provider` and the
   `openai_account` provider, and no partial answer appears.

### TC-005 - Sign out removes the credential

**Preconditions:** TC-002 completed (a credential is stored).

**Steps:**

1. In the prompt field type `/provider_reset` and press `Enter`.
2. In the "Reset provider" dialog press `Down` until
   `OpenAI Account (ChatGPT)` is highlighted, then press `Enter`.
3. Close the dialog if one remains, then run `/provider` and press `Enter` to
   open the provider list.
4. Look at the entry for `OpenAI Account (ChatGPT)`.
5. Select it with `Enter`.

**Test data:** The commands `/provider_reset` and `/provider`; the highlighted
entry `OpenAI Account (ChatGPT)`.

**Expected results:**

1. After step 2 the stored credential row for `openai_account` no longer exists
   in the provider authentication store, and the provider reports as not
   configured.
2. In step 4 the entry is no longer offered as a configured provider.
3. In step 5 the device-authorization dialog of TC-002 opens again, because the
   disabled mark from the reset is cleared by the new sign-in.
4. Cancel with `Esc` at the end of the case so no new credential is created.

### TC-006 - Cancelling and expiring leave the state unchanged

**Preconditions:** Clean state (run TC-005 first if signed in).

**Steps:**

1. Type `/provider`, press `Enter`, highlight `OpenAI Account (ChatGPT)`, press
   `Enter` and wait for the device-code dialog.
2. Press `Esc` to cancel.
3. Repeat step 1, note the code, and do **not** approve it in the browser. Wait
   until the code's lifetime elapses (about 15 minutes).
4. In the prompt field type `/provider show` and press `Enter`.

**Test data:** No text is entered in the browser; the code is left unapproved.

**Expected results:**

1. After `Esc` the dialog closes, the transcript records no credential, and
   `provider_auth` holds no `openai_account` row.
2. After the code elapses the dialog closes with an error line saying the code
   expired and that the flow can be started again; codemason keeps running and
   the next prompt is accepted normally.
3. `/provider show` lists no `openai_account` provider.
4. Sending a message with a model of `openai_account` (if one is still selected)
   fails with a message naming `/provider` as the way to sign in, and does not
   panic or leave the session wedged.

### TC-007 - Import an existing Codex CLI sign-in

**Preconditions:** Prerequisite 6: `~/.codex/auth.json` has `auth_mode` set to
`chatgpt` and a `tokens` object, and you copied it to `~/auth.json.before`.
Clean codemason credential state (TC-005 first).

**Steps:**

1. Type `/provider`, press `Enter`, highlight `OpenAI Account (ChatGPT)` and
   press `Enter`.
2. When the dialog offers the existing Codex CLI sign-in, accept it (confirm
   with the accepting button rather than cancelling).
3. After the model picker appears, choose a model and close the "Provider
   configured" dialog.
4. Send the prompt `Say hello.` and wait for the answer.
5. Back in the shell run `cmp ~/.codex/auth.json ~/auth.json.before` and print
   its exit code.

**Test data:** The prompt `Say hello.`; the existing file `~/.codex/auth.json`.

**Expected results:**

1. Step 2 copies the access token, refresh token, id token and account id into
   the `provider_auth` row for `openai_account`, and no device code is requested
   from the authorization service.
2. The turn in step 4 answers normally, proving the imported access token and
   account id are the ones sent.
3. `cmp` reports no difference and exits 0: codemason did not modify the Codex
   file.
4. With the Codex file absent, step 2 does not offer the import and the
   device-authorization dialog opens instead.

### TC-008 - Headless run signs in and answers without a browser on that machine

**Preconditions:** Clean state (TC-005). Access to a terminal; the machine may
have no graphical session (for example an SSH session), which is the point of
the case.

**Steps:**

1. In the terminal run `cdmn run` in the scratch project folder and open a
   session with the scratch project selected.
2. Type `/provider`, press `Enter`, move with the arrow keys to
   `OpenAI Account (ChatGPT)` and press `Enter`.
3. Read the code and URL printed in the terminal, approve them in a browser on
   another device, and wait for codemason to move to the model picker.
4. Pick a model, then send `Say hello.` and wait for the answer.

**Test data:** The device code from the terminal; the prompt `Say hello.`

**Expected results:**

1. The login completes with no listening socket opened on the headless
   machine's loopback interface and no browser launched there.
2. The code and URL are printed once; the access token, refresh token, id token
   and device authorization id are not printed anywhere.
3. The model picker and the answer behave as in TC-002 and TC-003.

## Cleanup

1. Sign out so no credential is left behind: `/provider_reset`, highlight
   `OpenAI Account (ChatGPT)`, press `Enter`.
2. Confirm the `provider_auth` row for `openai_account` is gone from the
   codemason storage database.
3. Remove the scratch file copy and any pasted device codes:
   `rm ~/auth.json.before` and clear the scratch text editor's buffer.
4. Delete the scratch project folder if it was created for this run.
5. Revoke the codemason session on the OpenAI side if you want the issued tokens
   invalidated immediately: sign in at `https://chatgpt.com`, open the account's
   security settings and sign out of the Codex app session used for the test.
6. If you reset the provider during TC-005, note that the
   `provider_openai_account_disabled` mark it leaves is expected; a new sign-in
   clears it.
