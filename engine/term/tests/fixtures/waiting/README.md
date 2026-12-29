# Waiting-prompt fixtures (issue #18)

Plain text screens, one row per line, for `src/waiting.rs`. Where each one
comes from:

- **Captured** from a real pane with `tmux capture-pane -p` in WSL at 120x40:
  - `claude-trust.txt`: Claude Code 2.1.174's folder-trust prompt.
  - `claude-trust-unnumbered.txt`: Claude Code 2.1.337's folder-trust prompt, its options without numbers and `No, exit` chosen first (ahjo-iclt), captured 2026-12-07 in a fresh repository, the folder shortened.
  - `claude-ask.txt`, `claude-ask-several.txt` and `claude-ask-several-next.txt`: Claude Code 2.1.358's own multiple-choice question, captured 2026-12-25 in a scratch folder: one answer, several answers with the first ticked, and the same with the mark on `Next`, the row without a number (ahjo-0aqp).
  - `codex-asked-in-turn.txt`: Codex 0.180.0 in Plan mode after two turns that each ended with a question (`request_user_input_async`), its composer empty again, captured 2026-12-29, the folder and the usage limits cut (ahjo-p22c).
  - `top.txt`, `vim.txt`, `shell.txt` and `man-page.txt`: programs that never wait.
  - `codex-update.txt`: Codex 0.167's update menu at start, at 94x43.
  - `codex-update-wide.txt`: Codex 0.170's update menu, met by `ahjo session launch` with a brief and `--harness codex`, its first option on one row.
- **Captured mid-turn**, for `src/waiting/harness.rs`'s `working()`:
  - `claude-working.txt`: Claude Code on its `·` spinner frame, 8 minutes into a turn.
  - `claude-agents.txt`: Claude Code mid-turn with three background agents listed under its footer, the editor eight rows above the bottom (ahjo-xb6). The bottom of a live 72-column pane, captured 2026-12-01 with `capture-pane -p`, a scratch path shortened.
  - `codex-working.txt`: Codex 0.170 working, its status without a leading bullet and a `└ Tip:` row under it.
  - `codex-background-wait.txt`: Codex mid-turn waiting on a background terminal, with the command's `└ export …` preview row and a `└ Tip:` row under its status (ahjo-ro1). It's the bottom of a live relay seat, captured 2026-11-30 with `capture-pane -p` at 160 columns. Two escapes are put back that plain text loses: the editor placeholder's dim attribute, and the cursor in the editor at column 2, where Codex keeps it.
- **Codex's own snapshot tests**, codex-rs `tui/src/bottom_pane/approval_overlay`. Codex 0.134 doesn't start in WSL here, so these weren't captured:
  - `codex-network.txt` is the `network_exec_prompt` snapshot.
  - `codex-narrow.txt` is the 40x7 clipped exec approval, where the question is cut off.
  - `codex-exec.txt` is an exec approval put together from the strings in `approval_overlay.rs`.
- **Codex 0.179.0's own snapshot tests**, `codex-rs/tui/src/bottom_pane` at `rust-v0.179.0`, trailing blanks cut (ahjo-p22c). None was met in a live Codex:
  - `codex-question*.txt`: the `request_user_input` snapshots `options`, `freeform` (`-words`), `wrapped_url` (`-wrapped`), `footer_wrap`, `options_notes_visible` (`-notes`), `auto_resolution_countdown`, `hidden_options_footer`, `long_option_text` and `unanswered_confirmation`.
  - `codex-form*.txt`: the `mcp_server_elicitation` snapshots `numeric_form_validation`, `mcp_form_wrapped_url` (`-options`), `approval_form_with_session_persist` (`-allow`) and `text_configured_key_chords` (`-words`).
- **Reconstructed:** `claude-permission.txt` is a Claude Code permission prompt, laid out like the captured trust prompt. Replace it with a capture at the milestone's end-to-end check.- **Captured from Antigravity CLI 1.5.21** with `capture-pane -p -e` at 120 columns, 2026-12-01, so its colours stay: the account's address and the scratch folder replaced.
  - `antigravity-idle.txt`: the composer between its rules after two turns, `? for shortcuts` in the footer.
  - `antigravity-fresh.txt`: a new conversation, the composer holding its grey `Auto mode: …` placeholder.
  - `antigravity-working.txt`: mid-turn, running a command, `esc to cancel` in the footer.
  - `antigravity-trust.txt`: the folder-trust question at start.
- **Captured from Freehand 0.1.5** with `capture-pane -p -e` at 120x40, 2026-12-10 (ahjo-d7we.2), the scratch folder shortened to `/work`:
  - `freehand-trust.txt`: the folder-trust question at start, `❯ Yes, I trust this folder` chosen.
  - `freehand-idle.txt`: the composer between its rules after one turn, its grey `Ask anything` placeholder, the user's message quoted in history.
  - `freehand-typed.txt`: a message typed into the composer, not yet sent.
  - `freehand-thinking.txt`: mid-turn, `● Writing… · esc to interrupt` over the composer and `enter queues a message` in the footer.
  - `freehand-working.txt`: mid-turn, a running command's row hanging under the status.
- **Written by hand** in the shapes above, for `src/waiting/choices.rs`: `unnumbered-wrapped.txt` (an option without a number over two rows), `numbered-scrolled.txt` (the first options out of sight), `numbered-nested.txt` (numbers inside an option's text) and `numbered-ten.txt` (ten options).
- **Composers, captured** with `capture-pane -p -e` at 120x40, 2026-12-28 (ahjo-nr47), in throwaway sessions: the bottom of each screen, the scratch folder shortened to `/work`. Claude Code 2.1.358, Codex 0.180.0, Pi 1.10.0 and Grok 2.0.30 in minimal mode:
  - `claude-named.txt`, `codex-empty.txt`, `pi-empty.txt` and `grok-minimal-empty.txt`: nothing written. Claude Code's upper rule ends in the session's name; Codex shows its dim placeholder. Codex's end by putting the cursor back where it was, which plain text loses.
  - `claude-suggested.txt`: Claude Code's grey suggestion of what to say next, dim.
  - `claude-typed.txt` and `codex-typed.txt`: a message half written.
  - `claude-paragraphs.txt`, `codex-paragraphs.txt`, `pi-typed.txt` and `grok-minimal-typed.txt`: one with an empty line in it.
  - `claude-tall*.txt`: whole screens of 80x16, 2026-12-29 (ahjo-88tt.35), whose draft is taller than the pane, so that its start is off the screen: the cursor at its end, the cursor further up, a draft of one wrapped line, and one whose prompt still shows but not the rule over it. They end by putting the cursor back.
  - `claude-shell-mode.txt` and `codex-shell-mode.txt`: the mode that `!` opens, with nothing after it.
  - `codex-filled-*.txt` and `codex-bare-*.txt`: the same composer in its other two styles. Codex 0.180.0 fills it where the terminal answers at start what its background colour is (here a tmux `window-style`), draws rules where it does not, and draws neither with `TERM=screen`, which has 16 colours.
