# The tests of heavy and gpu-lock, and what became of each

Host's admission is to replace `heavy` and `gpu-lock`. Each of their tests
(47 and 66, counted on 2026-12-23) is in a table below, with the test here
that holds Host to the same, or the reason there is none.

- **Carried** names the tests. They are in `engine/admission/tests/decide.rs`
  (D), `areas/host/node/tests/admission.rs` (A), `starter.rs` (S),
  `readings.rs` (R) and `needs.rs` (N) beside it, and
  `bin/ahjo/tests/host_run.rs` (B), which runs `ahjo host run` itself; (u) is
  a unit test in this folder.
- **Dropped** says why Host does not do it.
- **Open** is neither: Host needs it, and no test holds it to it yet.

heavy's own jobs reach Host's estimates only when those are made from the
record: at the cutover, delete `estimates.json` so that the next starter makes
it again.

## heavy: `test_heavy.py` (38)

| Test there | Here |
| --- | --- |
| `third_job_waits_for_a_slot_and_says_why` | Changed. There are no slots: only jobs that use every core are counted. D `two_jobs_that_use_every_core_run_at_once` |
| `low_windows_memory_holds_admission` | Carried. R `the_cache_is_handed_back_once_for_a_request_that_waits_for_windows`, D `what_the_user_holds_back_is_waited_for_however_long` |
| `declared_windows_need_waits_for_floor_plus_need` | Carried. D `a_windows_job_counts_until_its_ramp_ends`, `a_windows_need_that_can_never_fit_is_refused_as_it_asks`; R `the_cache_is_handed_back_once_for_a_request_that_waits_for_windows` |
| `a_ramping_windows_job_counts_until_its_ramp_ends` | Carried. D `a_windows_job_counts_until_its_ramp_ends` |
| `windows_that_does_not_answer_holds_admission` | Carried. R `windows_that_is_late_holds_up_everyone`, `windows_that_fails_keeps_its_floor_until_it_failed_again_and_again`. One that cannot be asked at all holds up only who needs it: R `windows_that_cannot_be_asked_holds_up_only_who_needs_it` |
| `slot_lives_until_last_inheriting_process_exits` | Carried, by the group and not by a descriptor. S `a_daemon_left_behind_keeps_the_room_and_hears_the_signals` |
| `job_waits_for_room_under_the_shared_slice_cap` | Carried. D and A `small_jobs_pass_a_large_one_that_does_not_fit_yet`, `small_jobs_pass_a_large_one_that_starts_once_it_fits` |
| `only_clean_page_cache_counts_as_room` | Changed. Page cache is never held, dirty or not: held is anon, shmem and kernel. R `a_group_that_does_not_answer_is_told_and_what_no_grant_holds_counts` |
| `kernel_residue_in_an_empty_slice_does_not_block_a_full_budget_job` | Carried. R `a_group_that_does_not_answer_is_told_and_what_no_grant_holds_counts` (an empty slice holds 0), D `a_job_that_needs_the_whole_pool_starts_in_an_empty_one` |
| `cache_left_by_finished_jobs_is_room_beside_a_running_one` | Carried, as no cache counts. R `a_group_that_does_not_answer_is_told_and_what_no_grant_holds_counts` |
| `scope_timeout_does_not_start_or_claim_resources` | Changed. A job that fits the machine has no time limit on its wait. One told to stop leaves nothing: A `a_request_told_to_stop_is_taken_back`, S `a_signal_before_the_gate_opens_prevents_the_start` |
| `nested_call_does_not_take_a_second_slot` | Carried. S `a_job_inside_a_job_uses_its_room` |
| `run_and_scope_share_atomic_reservations` | Carried. A `twenty_asking_at_once_never_pass_the_limits`. Host has one way to ask |
| `simultaneous_scopes_cannot_overbook` | Carried. A `twenty_asking_at_once_never_pass_the_limits` |
| `pending_reservations_reduce_host_headroom` | Carried. A `promises_not_yet_used_count_against_the_floor` |
| `actual_use_and_unallocated_reservations_are_not_double_counted` | Carried. D `what_running_jobs_were_promised_counts_before_they_take_it` |
| `impossible_requests_fail_immediately` | Carried for too much: A `a_request_above_the_machine_is_refused_with_the_numbers_and_delays_nobody`. What is no number: B `a_wrong_command_line_is_refused_in_words_and_asks_for_nothing` |
| `crash_releases_reservation_and_slot` | Changed. A killed starter's job goes on and keeps its room. A `a_killed_starter_leaves_its_grant_to_the_group_and_its_plan_to_nobody` |
| `nested_call_reuses_scope_and_rejects_larger_reservation` | Carried. S `a_job_inside_a_job_uses_its_room` |
| `live_cgroup_retains_slot_after_all_descriptors_close` | Carried. S `a_daemon_left_behind_keeps_the_room_and_hears_the_signals` |
| `unspecified_or_zero_memory_reserves_full_budget` | Carried for a job of an unknown kind: N `a_job_nobody_knows_is_given_what_it_declares_or_the_cautious_most`. A known kind has its estimate. Changed for a declared 0, which is refused: B `a_wrong_command_line_is_refused_in_words_and_asks_for_nothing` |
| `imported_windows_acquire_api_returns_one_retained_fd` | Dropped. Host has no Python import; what still uses it is ahjo-n292's |
| `imported_windows_positive_reservation_releases_before_slot_reuse` | Dropped, as the one above |
| `runtime_cap_allows_larger_request_and_status_matches` | Dropped. The pool's size is a setting its caller gives, not read from the slice. Lowered under running jobs: A `limits_lowered_under_running_grants_only_hold_back_new_ones` |
| `runtime_budget_respects_lower_ancestor_cap_and_usage` | Dropped. Host does not read the limits of the slices above its own; the machine sets none there |
| `larger_runtime_cap_still_counts_other_user_reservations` | Dropped. One user asks |
| `inactive_slice_uses_loaded_runtime_property_and_finite_fallback` | Dropped. The pool's size is a setting |
| `crash_while_creating_reservation_does_not_block_future_work` | Carried. A `killed_at_any_step_a_job_leaves_a_whole_ledger_and_loses_no_line` |
| `heavy_leaves_the_callers_stdin_to_the_caller_and_the_job` | Carried for the job: S `a_job_has_its_callers_input_output_and_folder_and_nothing_open_of_its_starters`. For the programs Host asks: B `the_programs_host_asks_leave_the_callers_input_to_the_job` |
| `a_job_that_fits_passes_one_waiting_for_memory_and_status_says_so` | Carried for the order: A `small_jobs_pass_a_large_one_that_starts_once_it_fits`. For the words: B `a_job_that_waits_says_why_and_one_that_takes_the_whole_pool_says_so` |
| `an_old_waiter_goes_to_the_front_and_is_no_longer_passed` | Carried. A `a_request_that_waited_long_starts_before_later_ones_of_its_class`, D `room_is_kept_for_an_old_request_until_its_process_is_gone` |
| `a_job_that_cannot_start_on_an_empty_pool_is_told_and_never_holds_the_front` | Changed. It is refused in time. A `a_request_agents_leave_no_room_for_holds_nobody_up_and_is_refused_in_time` |
| `status_shows_a_live_waiter_whose_record_is_mid_update_or_unreadable` | Dropped. There is one file, replaced whole; one that cannot be read refuses everyone: A `a_ledger_that_cannot_be_read_refuses_everyone_and_is_left_as_it_is` |
| `run_warns_when_it_reserves_the_whole_slice` | Carried. B `a_job_that_waits_says_why_and_one_that_takes_the_whole_pool_says_so` |
| `sccache_starts_before_the_job_and_outside_its_slot` | Carried. S `sccache_is_started_before_the_job_and_outside_it` |
| `a_wrapper_that_is_not_sccache_is_left_alone` | Carried. (u) `it_is_the_wrapper_cargo_would_start` |
| `the_scope_names_only_the_program_so_the_journal_keeps_no_arguments` | Carried. (u) `systemd_is_told_the_limits_and_the_programs_name` |
| `unavailable_manager_fails_without_running` | Carried. S `the_exit_codes_are_the_ones_callers_know`, `a_scope_that_never_appears_is_given_up_with_its_room`; and before the wait: B `a_systemd_that_starts_nothing_is_found_before_the_wait` |

## heavy: `test_host_claims.py` (9)

| Test there | Here |
| --- | --- |
| `every_event_is_as_the_sample_ahjo_reads_says` | Changed. Writer and reader share the contract's types, so no sample stands between them. That a Host job is read back: S `a_second_job_of_a_measured_kind_is_given_what_its_kind_held` |
| `a_record_that_cannot_be_written_changes_nothing_but_stderr` | Carried. A `a_record_that_cannot_be_written_loses_no_line_and_holds_nobody_up` |
| `a_job_runs_when_the_recorder_itself_is_gone_or_broken` | Dropped. The recorder is not a file of its own |
| `ctrl_c_while_the_grant_is_written_gives_the_slot_back` | Carried. S `a_signal_before_the_gate_opens_prevents_the_start`, `killed_at_any_step_a_starter_leaves_no_job_or_a_job_with_its_grant` |
| `the_next_line_says_how_many_were_lost` | Changed. None is lost: lines wait in the ledger. A `a_record_that_cannot_be_written_loses_no_line_and_holds_nobody_up` |
| `a_line_cut_short_by_a_full_disk_does_not_swallow_the_next` | Carried. A `a_record_that_cannot_be_written_loses_no_line_and_holds_nobody_up` |
| `writers_at_once_tear_no_line` | Carried among Host's own, which write under the lock: A `twenty_asking_at_once_never_pass_the_limits` reads every line back. Open for Host beside heavy in one record: until the cutover (ahjo-dfmr) each has its own |
| `only_this_machines_own_queues_are_recorded` | Dropped. The record's path is given by the caller, and a test gives its own |
| `every_reason_a_tool_gives_has_a_kind` | Dropped. The reasons are one type, which the compiler checks |

## gpu-lock: `test_gpu_lock.py` (14)

| Test there | Here |
| --- | --- |
| `00_static_target_contract` | Dropped. It looks for words in gpu-lock's own source |
| `wrapper_usage_success_failure_custom_and_missing_lock` | Carried. S `the_exit_codes_are_the_ones_callers_know` (no ledger ends with 69, not 66). The usage text: B `a_wrong_command_line_is_refused_in_words_and_asks_for_nothing` |
| `same_user_serialization` | Carried. D `a_card_one_job_has_whole_goes_to_no_other` |
| `true_cross_user_serialization` | Dropped. One user asks |
| `direct_exit_waits_and_keeps_lock_until_owned_group_is_empty` | Carried. S `a_daemon_left_behind_keeps_the_room_and_hears_the_signals` |
| `python_close_fds_descendant_holds_for_direct_exit_zero_and_failure` | Carried, as the one above: no descriptor holds a grant |
| `node_background_spawn_holds_lock_until_group_empty` | Carried, as the one above |
| `waiter_blocks_for_close_fds_descendant_after_direct_parent_exit` | Carried, as the one above |
| `wrapper_sigkill_keeps_lock_until_owned_payload_exits` | Carried. A `a_killed_starter_leaves_its_grant_to_the_group_and_its_plan_to_nobody` |
| `wrapper_sigkill_guardian_holds_after_close_fds_parent_exits` | Carried, as the one above |
| `pending_term_while_acquiring_never_launches_payload` | Carried. S `a_signal_before_the_gate_opens_prevents_the_start` |
| `signal_relay_is_owned_group_only` | Carried. S `a_running_job_is_asked_what_its_starter_is_asked`. That no other process hears it follows from the group; no test looks at one |
| `bash_and_python_compatibility_apis` | Dropped, with `gpulock.sh` and `gpulock.py`: their users move to the command at the cutover (ahjo-dfmr) |
| `typescript_spawn_shape_uses_canonical_wrapper` | Dropped. How a caller starts a command is not Host's |

`test_memory_claims.py` runs seven of these a second time for jobs that share
the card. Host holds a grant the same way whatever it needs.

## gpu-lock: `test_memory_claims.py` (19)

| Test there | Here |
| --- | --- |
| `two_claims_overlap_and_overbudget_waits` | Carried. D `jobs_share_the_card_the_first_of_them_found_free` |
| `simultaneous_admission_is_atomic` | Carried by the one lock, shown for memory and not for the card: A `twenty_asking_at_once_never_pass_the_limits` |
| `observed_allocations_not_subtracted_twice` | Carried. D `what_a_running_job_took_of_the_card_counts_once` |
| `current_free_check_and_queued_cancellation` | Carried. D `an_old_request_for_card_memory_other_programs_use_is_refused` (it waits first), A `a_request_told_to_stop_is_taken_back` |
| `slow_telemetry_keeps_the_turn` | Carried for the answer that comes late, and is followed by the grant: R `a_card_that_is_late_or_full_at_first_is_waited_for`. That the request keeps its place before others is not shown with a late card |
| `a_budget_the_empty_gpu_has_no_room_for_is_refused_and_frees_the_queue` | Carried. D `an_old_request_for_card_memory_other_programs_use_is_refused` |
| `memory_a_finished_job_still_gives_back_is_waited_for` | Carried. R `a_card_that_is_late_or_full_at_first_is_waited_for` |
| `a_large_budget_waits_while_work_runs_or_memory_is_reserved` | Carried in the decision: D `what_a_running_job_took_of_the_card_counts_once` while work runs, `what_the_user_holds_back_is_waited_for_however_long` while memory is reserved. That it starts once the card is free again is not shown for either |
| `only_looks_in_a_row_at_an_empty_gpu_refuse` | Changed. The time is that of the request, not of looks in a row. Work that ended meanwhile does not refuse: A `a_job_that_ends_after_the_reading_does_not_have_a_request_refused` |
| `under_a_slice_a_job_keeps_its_turn_while_memory_comes_back` | Changed. A request that does not fit is passed until it is old: D `room_is_kept_for_an_old_request_until_its_process_is_gone`, `a_reserved_card_takes_no_new_job_and_leaves_memory_work_alone` |
| `failing_telemetry_does_not_refuse_a_job_that_waits_for_the_operator` | Carried while all of the card is reserved: R `a_failing_card_that_the_user_keeps_refuses_nobody` |
| `more_than_the_card_is_refused_when_asked_not_at_its_turn` | Carried. D `a_request_above_the_machine_is_refused_at_once_and_delays_nobody` |
| `invalid_impossible_and_unavailable_fail_before_payload` | Carried. R `a_card_that_fails_again_and_again_refuses_who_needs_it_with_its_words` (garbled, and two cards), S `the_exit_codes_are_the_ones_callers_know` (no ledger). A declared 0: B `a_wrong_command_line_is_refused_in_words_and_asks_for_nothing` |
| `shared_status_missing_command_and_close_fds_child` | Carried. S `the_exit_codes_are_the_ones_callers_know`, `a_daemon_left_behind_keeps_the_room_and_hears_the_signals` |
| `canonical_exclusive_and_shared_both_directions` | Carried. D `jobs_share_the_card_the_first_of_them_found_free` (whole after shared), `a_card_one_job_has_whole_goes_to_no_other` (shared after whole) |
| `stale_guardian_and_corrupt_ledger_fail_closed` | Carried for a broken ledger: A `a_ledger_that_cannot_be_read_refuses_everyone_and_is_left_as_it_is`, until somebody asks for `ahjo host repair`: A `a_repaired_ledger_has_the_live_jobs_with_their_last_figures_and_starters`. Changed for a starter that is gone, whose grant ends: A `a_pid_given_again_and_another_boot_hold_nothing` |
| `oversized_ledger_capacity_fails_closed` | Carried for sizes that cannot be: A `a_ledger_that_cannot_be_read_refuses_everyone_and_is_left_as_it_is`. The card's size is read, not kept |
| `same_inode_excludes_direct_apis_both_directions` | Dropped with `gpulock.sh` and `gpulock.py`. While both tools run, nothing keeps them apart: the cutover changes them at once (ahjo-dfmr) |
| `cross_user_shared_claims_coordinate` | Dropped. One user asks |

## gpu-lock: `test_queue.py` (19)

| Test there | Here |
| --- | --- |
| `older_exclusive_runs_before_later_small_arrivals` | Changed. Small ones pass until the large one is old: D `an_old_request_keeps_memory_only_once_the_card_is_free`, A `a_request_that_waited_long_starts_before_later_ones_of_its_class` |
| `guardian_sigkill_retains_both_modes_and_reclaims_after_descendants` | Carried for the grant, which stays with the group and ends with it: A `a_killed_starter_leaves_its_grant_to_the_group_and_its_plan_to_nobody`. Shown for a job without the card. That others wait meanwhile is not shown; it follows from the grant |
| `dead_waiter_removed_without_manual_poll_and_controller_restart` | Carried for the waiter, whom the next change of the ledger by anybody removes: A `a_killed_starter_leaves_its_grant_to_the_group_and_its_plan_to_nobody`. That a request waiting behind it then starts is not shown. There is no controller |
| `operator_drain_recovery_release_and_compatibility` | Carried. A `a_reserved_card_goes_to_no_new_job_and_running_ones_finish`, without the Python import |
| `the_last_release_touches_idle_and_a_whole_reservation_holds_it` | Open. Host has no idle event yet; its users need one before the cutover (ahjo-dfmr) |
| `idle_expiry_without_agent_status_does_not_renew` | Open. Warm sessions that yield are left out of this part (design scenario 19) |
| `unresponsive_adapter_preserves_claim_and_reports_blocker` | Open, with yield |
| `advice_trigger_cooldown_and_failed_fallback` | Dropped. No model is asked about the order |
| `reserved_exclusive_head_does_not_stall_fitting_shared_work` | Carried. D `a_reserved_card_takes_no_new_job_and_leaves_memory_work_alone` |
| `controller_loss_during_idle_recovers_without_new_submit` | Dropped for the controller, which Host has none of. Open for idle, with yield |
| `interrupted_python_acquire_cleans_queue_while_caller_stays_alive` | Carried for a request: A `a_request_that_fails_is_taken_back`, `a_request_told_to_stop_is_taken_back` |
| `fitting_warm_session_keeps_partial_reservation_and_yields_for_drain` | Open, with yield |
| `fairness_protects_oldest_eligible_with_reservation_blocked_head` | Changed. Age decides, not how many passed: D `how_long_a_request_waits_before_room_is_kept_is_a_setting`. Open for an old request behind one the reserved card holds back |
| `safe_idle_yields_on_reservation_and_contention_before_expiry` | Open, with yield |
| `busy_boundary_observes_yield_but_is_not_stopped` | Open, with yield |
| `prior_admission_status_and_yield_cannot_stop_fresh_session` | Open, with yield |
| `atomic_snapshot_survives_writer_kill_before_and_after_publish` | Carried. A `killed_at_any_step_a_job_leaves_a_whole_ledger_and_loses_no_line` |
| `missing_migrated_snapshot_fails_closed_instead_of_forgetting_reservation` | Carried. A `a_ledger_is_made_only_where_there_is_none_and_no_job_runs` |
| `malformed_external_status_and_notification_remain_local_blockers` | Open, with yield |

## gpu-lock: `test_heavy_integration.py` (7)

One starter takes memory and card together, so nothing is handed from one
tool to another.

| Test there | Here |
| --- | --- |
| `unavailable_and_empty_admission_fail_closed` | Dropped. There is no second tool to be missing |
| `unknown_host_budget_reserves_11_gib` | Carried. N `a_job_nobody_knows_is_given_what_it_declares_or_the_cautious_most` |
| `invalid_budget_releases_gpu_claim` | Changed. The number is read before anything is asked for: B `a_wrong_command_line_is_refused_in_words_and_asks_for_nothing` |
| `real_heavy_timeout_releases_gpu_claim_without_launch` | Carried. A `a_card_job_that_waits_for_memory_leaves_the_card_to_others` |
| `real_scope_preserves_gpu_ownership_through_close_fds_child` | Carried with a scope that is made up. S `a_daemon_left_behind_keeps_the_room_and_hears_the_signals` |
| `real_scope_oom_releases_gpu_claim` | Open. No test has the kernel kill a job. One killed in any way ends its claim: S `the_exit_codes_are_the_ones_callers_know`; one whose group says that the kernel did is said and listed as that: B `a_job_the_kernel_killed_for_memory_is_said_and_listed_as_that` |
| `real_scope_cancellation_releases_gpu_claim` | Carried with a scope that is made up. S `a_running_job_is_asked_what_its_starter_is_asked` |

## gpu-lock: `test_activate.py` (2), `test_persistence.py` (3), `test_sessions.py` (2)

| Test there | Here |
| --- | --- |
| `migration_keeps_mutex_inode_and_cutover_reads_snapshot` | Dropped. Host takes over no earlier state. That the lock's file stays: A `twenty_asking_at_once_never_pass_the_limits` |
| `migration_refuses_owned_work` | Carried for Host's own slice: A `a_ledger_is_made_only_where_there_is_none_and_no_job_runs`. Open for jobs of the old tools: ahjo-dfmr's |
| `failed_admission_publication_cleans_actual_durable_membership` | Carried. A `a_request_that_fails_is_taken_back`, `killed_at_any_step_a_job_leaves_a_whole_ledger_and_loses_no_line` |
| `empty_authoritative_snapshot_never_reinitializes_state` | Carried. A `a_ledger_that_cannot_be_read_refuses_everyone_and_is_left_as_it_is` |
| `interrupted_initial_migration_repairs_marker_even_without_state_change` | Dropped. There is one file and no marker |
| `recovered_current_session_clears_each_obsolete_diagnostic` | Open, with yield |
| `session_recovery_preserves_independent_ownership_loss` | Open, with yield |

## What they do that no test of theirs holds

| What | Here |
| --- | --- |
| gpu-lock's `--lease-fd` | Dropped. It let a project's own lock live as long as the job; a job can take that lock itself |
| `gpulock.py`, `gpulock.sh` | Dropped, as above |
| gpu-lock's idle event | Open, as above |
| heavy scope's limit of 900 s on a wait | Dropped. A job that fits gets its turn, and one that never can is refused |
| heavy's check of the slices above the pool | Dropped, as above |
| A terminal that closes over a job started from bash | Changed. bash sends its jobs a hangup of its own beside the terminal's, and nothing tells that one from a hangup a person sends to the starter alone. So it is passed on, and the job can hear two. One is not passed on where the terminal sent it to all: S `a_hangup_the_terminal_sent_the_job_too_is_not_passed_on` |
| heavy's limit of 2 GiB on a job's swap | Carried. (u) `systemd_is_told_the_limits_and_the_programs_name` |
| The sum of the ceilings against the pool | Unchecked, on purpose: in the replay of the record it was above the pool 83 times, 68 minutes in all. What the pool does under that pressure is tried live at the cutover (ahjo-dfmr) |
