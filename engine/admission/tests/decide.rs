//! The scenarios of Host's design (section 8) a pure decision can show, and
//! the two cases that made it: a model that touches far more than it holds,
//! and builds that ask for far more than they use.

use ahjo_admission::*;

const GIB: u64 = 1 << 30;
const MINUTE: u64 = 60_000;
/// Any moment well after zero.
const NOW: u64 = 1_000 * MINUTE;

fn settings() -> Settings {
    Settings {
        pool: 16 * GIB,
        wsl_total: 31 * GIB,
        wsl_floor: 8 * GIB,
        windows_floor: 4 * GIB,
        windows_ramp_ms: 3 * MINUTE,
        all_core_jobs: 2,
        card_headroom: GIB / 2,
        front_after_ms: 10 * MINUTE,
        repeated_within_ms: 30_000,
    }
}

fn readings() -> Readings {
    Readings {
        wsl_available: Some(26 * GIB),
        windows_available: Some(12 * GIB),
        card_total: Some(16 * GIB),
        card_free: Some(14 * GIB),
        pool_other: Some(0),
        ..Readings::default()
    }
}

/// A job that holds and may touch the same, on no card and few cores.
fn memory(gib: u64) -> Needs {
    Needs {
        hold: gib * GIB,
        ceiling: gib * GIB,
        windows: 0,
        card: None,
        all_cores: false,
    }
}

fn on_card(card: CardNeed) -> Needs {
    Needs {
        card: Some(card),
        ..memory(1)
    }
}

fn asks(id: &str, minutes_ago: u64, needs: Needs) -> Request {
    Request {
        id: id.into(),
        class: Class::Agent,
        asked_at: NOW - minutes_ago * MINUTE,
        repeated_at: NOW,
        needs,
        is_change: false,
    }
}

fn runs(id: &str, needs: Needs) -> Granted {
    Granted {
        id: id.into(),
        granted_at: NOW - 30 * MINUTE,
        needs,
    }
}

fn ledger(granted: &[Granted], waiting: &[Request]) -> Ledger {
    Ledger {
        granted: granted.to_vec(),
        waiting: waiting.to_vec(),
        ..Ledger::default()
    }
}

/// The readings while `granted` jobs hold all they were promised.
fn all_held(granted: &[Granted]) -> Readings {
    let mut readings = readings();
    for job in granted {
        readings.held.insert(job.id.clone(), job.needs.hold);
        readings.wsl_available = readings.wsl_available.map(|free| free - job.needs.hold);
    }
    readings
}

/// The answer when every granted job answers: with 0 where `readings`
/// says nothing of it.
fn answer(ledger: &Ledger, readings: &Readings, request: &Request) -> Answer {
    let mut readings = readings.clone();
    for job in &ledger.granted {
        readings.held.entry(job.id.clone()).or_insert(0);
    }
    decide(ledger, &readings, &settings(), request, NOW)
}

#[track_caller]
fn grants(ledger: &Ledger, readings: &Readings, request: &Request) {
    let answer = answer(ledger, readings, request);
    assert!(matches!(answer, Answer::Grant { .. }), "{answer:?}");
}

#[track_caller]
fn waits(ledger: &Ledger, readings: &Readings, request: &Request, limit: Limit, behind: bool) {
    match answer(ledger, readings, request) {
        Answer::Wait {
            short,
            behind_another,
        } => assert_eq!((short.limit, behind_another), (limit, behind)),
        other => panic!("{other:?}"),
    }
}

#[track_caller]
fn refuses(ledger: &Ledger, readings: &Readings, request: &Request, limit: Limit) {
    match answer(ledger, readings, request) {
        Answer::Refuse(short, _) => assert_eq!(short.limit, limit),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_request_above_the_machine_is_refused_at_once_and_delays_nobody() {
    let huge = asks("huge", 0, memory(17));
    refuses(&ledger(&[], &[]), &readings(), &huge, Limit::Pool);
    let card = asks("card", 0, on_card(CardNeed::Memory(16 * GIB)));
    refuses(&ledger(&[], &[]), &readings(), &card, Limit::Card);
    let old = asks("huge", 60, memory(17));
    grants(
        &ledger(&[], &[old]),
        &readings(),
        &asks("small", 0, memory(2)),
    );
}

#[test]
fn small_jobs_pass_a_large_one_that_does_not_fit_yet() {
    let running = [runs("running", memory(8))];
    let large = asks("large", 5, memory(10));
    let waiting = [
        large.clone(),
        asks("a", 1, memory(2)),
        asks("b", 1, memory(2)),
    ];
    let (now, read) = (ledger(&running, &waiting), all_held(&running));
    waits(&now, &read, &large, Limit::Pool, false);
    grants(&now, &read, &waiting[1]);
    grants(&now, &read, &waiting[2]);
    // It starts as soon as it fits, before anything asked later.
    let emptied = ledger(&[], &waiting);
    grants(&emptied, &readings(), &large);
}

#[test]
fn a_job_the_agents_leave_no_room_for_is_refused_at_the_wait_setting() {
    let mut read = readings();
    read.wsl_available = Some(17 * GIB);
    let early = asks("large", 9, memory(10));
    waits(&ledger(&[], &[]), &read, &early, Limit::WslFloor, false);
    let late = asks("large", 10, memory(10));
    refuses(&ledger(&[], &[]), &read, &late, Limit::WslFloor);
    // It never held the others up.
    grants(&ledger(&[], &[late]), &read, &asks("small", 0, memory(4)));
}

#[test]
fn room_is_kept_for_an_old_request_until_its_process_is_gone() {
    let running = [runs("running", memory(8))];
    let read = all_held(&running);
    let mut old = asks("old", 10, memory(10));
    let small = asks("small", 0, memory(2));
    let now = ledger(&running, std::slice::from_ref(&old));
    waits(&now, &read, &old, Limit::Pool, false);
    waits(&now, &read, &small, Limit::Pool, true);

    old.repeated_at = NOW - 31_000;
    grants(&ledger(&running, &[old]), &read, &small);
}

#[test]
fn how_long_a_request_waits_before_room_is_kept_is_a_setting() {
    let running = [runs("running", memory(8))];
    let read = all_held(&running);
    let now = ledger(&running, &[asks("large", 3, memory(10))]);
    let small = asks("small", 0, memory(2));
    grants(&now, &read, &small);
    let sooner = Settings {
        front_after_ms: 2 * MINUTE,
        ..settings()
    };
    let answer = decide(&now, &read, &sooner, &small, NOW);
    assert!(matches!(answer, Answer::Wait { .. }), "{answer:?}");
}

#[test]
fn a_higher_class_is_never_held_back() {
    let running = [runs("running", memory(8))];
    let read = all_held(&running);
    let old = asks("agent", 60, memory(10));
    let now = ledger(&running, &[old]);
    let user = Request {
        class: Class::User,
        ..asks("user", 0, memory(4))
    };
    grants(&now, &read, &user);
    // Of two that fit one at a time, the user's goes first.
    let both = ledger(&running, &[user]);
    waits(
        &both,
        &read,
        &asks("agent", 5, memory(6)),
        Limit::Pool,
        true,
    );
}

#[test]
fn a_job_waiting_for_memory_leaves_the_card_to_others_and_the_other_way_round() {
    let running = [runs("running", memory(14))];
    let read = all_held(&[]);
    let render = Needs {
        hold: 6 * GIB,
        ceiling: 6 * GIB,
        ..on_card(CardNeed::Memory(8 * GIB))
    };
    let waiting = asks("render", 5, render);
    let now = ledger(&running, std::slice::from_ref(&waiting));
    waits(&now, &read, &waiting, Limit::Pool, false);
    grants(
        &now,
        &read,
        &asks("small", 0, on_card(CardNeed::Memory(8 * GIB))),
    );

    // An old request for the card keeps no build waiting.
    let running = [runs("whole", on_card(CardNeed::Whole))];
    let old = asks("old", 60, on_card(CardNeed::Whole));
    let now = ledger(&running, std::slice::from_ref(&old));
    waits(&now, &all_held(&running), &old, Limit::Card, false);
    grants(&now, &all_held(&running), &asks("build", 0, memory(8)));
}

#[test]
fn an_old_request_keeps_memory_only_once_the_card_is_free() {
    let render = Needs {
        hold: 11 * GIB,
        ceiling: 11 * GIB,
        ..on_card(CardNeed::Whole)
    };
    let old = asks("render", 60, render);
    let build = asks("build", 0, memory(8));
    let on_the_card = [runs("other", on_card(CardNeed::Whole))];
    let now = ledger(&on_the_card, std::slice::from_ref(&old));
    grants(&now, &all_held(&on_the_card), &build);
    // Its place for the card is kept all the same.
    let shared = asks("shared", 0, on_card(CardNeed::Memory(GIB)));
    let on_part = [runs("part", on_card(CardNeed::Memory(GIB)))];
    let mut now = ledger(&on_part, std::slice::from_ref(&old));
    now.card_shared = 13 * GIB;
    waits(&now, &all_held(&on_part), &shared, Limit::Card, true);
    grants(&now, &all_held(&on_part), &build);

    let builds = [runs("other", memory(7))];
    let now = ledger(&builds, std::slice::from_ref(&old));
    waits(&now, &all_held(&builds), &old, Limit::Pool, false);
    waits(&now, &all_held(&builds), &build, Limit::Pool, true);
    waits(&now, &all_held(&builds), &shared, Limit::Pool, true);
}

#[test]
fn what_running_jobs_were_promised_counts_before_they_take_it() {
    let running = [runs("a", memory(5)), runs("b", memory(5))];
    // Nothing taken yet: 26 free, 8 floor, 10 promised, so 8 are left.
    let mut read = readings();
    grants(&ledger(&running, &[]), &read, &asks("c", 0, memory(6)));
    read.wsl_available = Some(23 * GIB);
    waits(
        &ledger(&running, &[]),
        &read,
        &asks("c", 0, memory(6)),
        Limit::WslFloor,
        false,
    );
    // A job that outgrew its promise counts at what it holds.
    read = readings();
    read.held.insert("a".into(), 7 * GIB);
    waits(
        &ledger(&running, &[]),
        &read,
        &asks("c", 0, memory(5)),
        Limit::Pool,
        false,
    );
}

#[test]
fn a_windows_job_counts_until_its_ramp_ends() {
    let windows = Needs {
        windows: 5 * GIB,
        ..memory(0)
    };
    let mut started = runs("first", windows.clone());
    let second = asks("second", 0, windows);
    grants(
        &ledger(std::slice::from_ref(&started), &[]),
        &readings(),
        &second,
    );
    started.granted_at = NOW - MINUTE;
    waits(
        &ledger(&[started], &[]),
        &readings(),
        &second,
        Limit::WindowsFloor,
        false,
    );
}

#[test]
fn a_windows_need_that_can_never_fit_is_refused_as_it_asks() {
    let mut read = readings();
    read.windows_total = Some(64 * GIB);
    let needs = |gib| Needs {
        windows: gib * GIB,
        ..memory(1)
    };
    let empty = ledger(&[], &[]);
    let most = asks("most", 0, needs(60));
    waits(&empty, &read, &most, Limit::WindowsFloor, false);
    let over = asks("over", 0, needs(61));
    refuses(&empty, &read, &over, Limit::WindowsFloor);
}

#[test]
fn without_windows_only_the_jobs_that_need_it_wait() {
    let read = Readings {
        windows_available: None,
        has_no_windows: true,
        ..readings()
    };
    let empty = ledger(&[], &[]);
    grants(&empty, &read, &asks("build", 0, memory(8)));
    let windows = Needs {
        windows: GIB,
        ..memory(1)
    };
    let editor = asks("editor", 0, windows);
    waits(&empty, &read, &editor, Limit::WindowsFloor, false);
}

#[test]
fn a_reserved_card_takes_no_new_job_and_leaves_memory_work_alone() {
    let mut now = ledger(&[], &[]);
    now.card_reserved = Some(CardNeed::Whole);
    let render = asks("render", 0, on_card(CardNeed::Memory(GIB)));
    waits(&now, &readings(), &render, Limit::Card, false);
    grants(&now, &readings(), &asks("build", 0, memory(8)));
    // Part of it: the rest is shared.
    now.card_reserved = Some(CardNeed::Memory(8 * GIB));
    grants(
        &now,
        &readings(),
        &asks("small", 0, on_card(CardNeed::Memory(5 * GIB))),
    );
    waits(
        &now,
        &readings(),
        &asks("large", 0, on_card(CardNeed::Memory(6 * GIB))),
        Limit::Card,
        false,
    );
}

#[test]
fn jobs_share_the_card_the_first_of_them_found_free() {
    let first = asks("first", 0, on_card(CardNeed::Memory(8 * GIB)));
    let shared = match answer(&ledger(&[], &[]), &readings(), &first) {
        Answer::Grant { card_shared } => card_shared.unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(shared, 14 * GIB - GIB / 2);
    let mut now = ledger(&[runs("first", first.needs)], &[]);
    now.card_shared = shared;
    // The first has taken none of its 8 yet, so the card still reads free.
    let second = asks("second", 0, on_card(CardNeed::Memory(6 * GIB)));
    waits(&now, &readings(), &second, Limit::Card, false);
    grants(
        &now,
        &readings(),
        &asks("second", 0, on_card(CardNeed::Memory(5 * GIB))),
    );
    waits(
        &now,
        &readings(),
        &asks("whole", 0, on_card(CardNeed::Whole)),
        Limit::Card,
        false,
    );
}

#[test]
fn a_card_one_job_has_whole_goes_to_no_other() {
    let mut now = ledger(&[runs("whole", on_card(CardNeed::Whole))], &[]);
    now.card_shared = 13 * GIB;
    for need in [CardNeed::Whole, CardNeed::Memory(GIB)] {
        let next = asks("next", 60, on_card(need));
        waits(&now, &readings(), &next, Limit::Card, false);
    }
}

#[test]
fn what_a_running_job_took_of_the_card_counts_once() {
    let first = runs("first", on_card(CardNeed::Memory(6 * GIB)));
    let mut now = ledger(&[first], &[]);
    now.card_shared = 13 * GIB;
    let mut read = readings();
    read.card_free = Some(8 * GIB);
    let next = |gib| asks("next", 60, on_card(CardNeed::Memory(gib * GIB)));
    // Taken off again, its 6 would leave 2 of these 8.
    grants(&now, &read, &next(7));
    waits(&now, &read, &next(12), Limit::Card, false);
}

#[test]
fn a_reading_that_does_not_answer_never_grants_and_never_refuses() {
    let old = asks("old", 60, on_card(CardNeed::Memory(GIB)));
    type Silence = fn(&mut Readings);
    let silent: [(Limit, Silence); 5] = [
        (Limit::Pool, |read| read.pool_other = None),
        (Limit::WslFloor, |read| read.wsl_available = None),
        (Limit::WindowsFloor, |read| read.windows_available = None),
        (Limit::Card, |read| read.card_total = None),
        (Limit::Card, |read| read.card_free = None),
    ];
    for (limit, silence) in silent {
        let mut read = readings();
        silence(&mut read);
        waits(&ledger(&[], &[]), &read, &old, limit, false);
    }
}

#[test]
fn a_card_that_is_taken_is_told_of_before_windows_that_was_not_read() {
    let running = [runs("a", on_card(CardNeed::Whole))];
    let now = ledger(&running, &[]);
    let mut read = all_held(&running);
    read.windows_available = None;
    let next = asks("next", 0, on_card(CardNeed::Whole));
    waits(&now, &read, &next, Limit::Card, false);
}

/// It waits for cores, and is told all the same that the card will not do.
#[test]
fn an_old_request_is_refused_for_the_card_though_windows_was_not_read() {
    let with_all = Needs {
        all_cores: true,
        ..memory(1)
    };
    let running = [runs("a", with_all.clone()), runs("b", with_all.clone())];
    let mut read = all_held(&running);
    read.windows_available = None;
    let render = Needs {
        card: Some(CardNeed::Memory(14 * GIB)),
        ..with_all
    };
    read.card_free = Some(14 * GIB);
    let now = ledger(&running, &[]);
    match decide(&now, &read, &settings(), &asks("render", 60, render), NOW) {
        Answer::Refuse(short, Refused::DoesNotFitAlone) => assert_eq!(short.limit, Limit::Card),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_running_job_that_does_not_answer_grants_nothing_and_refuses_nothing() {
    let running = [runs("a", memory(2))];
    let now = ledger(&running, &[]);
    let old = asks("old", 60, memory(10));
    let mut no_job = readings();
    no_job.wsl_available = Some(14 * GIB);
    let mut no_pool = all_held(&running);
    no_pool.pool_other = None;
    for read in [no_job, no_pool] {
        match decide(&now, &read, &settings(), &old, NOW) {
            Answer::Wait { short, .. } => {
                assert_eq!((short.limit, short.available), (Limit::Pool, None));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_reading_that_does_not_answer_costs_an_old_request_no_place() {
    let running = [runs("running", memory(7))];
    let render = Needs {
        card: Some(CardNeed::Memory(GIB)),
        ..memory(11)
    };
    let now = ledger(&running, &[asks("render", 60, render)]);
    let mut read = all_held(&running);
    read.card_free = None;
    waits(&now, &read, &asks("build", 0, memory(8)), Limit::Pool, true);
}

#[test]
fn a_job_that_needs_the_whole_pool_starts_in_an_empty_one() {
    let whole = asks("whole", 60, memory(16));
    grants(&ledger(&[], &[]), &readings(), &whole);
    // What no granted job holds counts, granted jobs or none, and is
    // waited for: it may go.
    let mut read = readings();
    read.pool_other = Some(7 * GIB);
    waits(&ledger(&[], &[]), &read, &whole, Limit::Pool, false);
    let running = [runs("running", memory(2))];
    let half = asks("half", 0, memory(8));
    waits(&ledger(&running, &[]), &read, &half, Limit::Pool, false);
}

#[test]
fn what_the_user_holds_back_is_waited_for_however_long() {
    let mut reserved = ledger(&[], &[]);
    reserved.card_reserved = Some(CardNeed::Whole);
    for need in [CardNeed::Whole, CardNeed::Memory(GIB)] {
        let old = asks("old", 600, on_card(need));
        waits(&reserved, &readings(), &old, Limit::Card, false);
    }
    let mut read = readings();
    read.windows_available = Some(3 * GIB);
    let old = asks("old", 600, memory(2));
    waits(&ledger(&[], &[]), &read, &old, Limit::WindowsFloor, false);
    let endless = Needs {
        windows: u64::MAX,
        ..memory(1)
    };
    let endless = asks("endless", 0, endless);
    waits(
        &ledger(&[], &[]),
        &readings(),
        &endless,
        Limit::WindowsFloor,
        false,
    );
}

#[test]
fn an_old_request_for_card_memory_other_programs_use_is_refused() {
    let mut read = readings();
    read.card_free = Some(8 * GIB);
    let need = on_card(CardNeed::Memory(12 * GIB));
    waits(
        &ledger(&[], &[]),
        &read,
        &asks("new", 0, need.clone()),
        Limit::Card,
        false,
    );
    refuses(
        &ledger(&[], &[]),
        &read,
        &asks("old", 10, need),
        Limit::Card,
    );
}

#[test]
fn two_jobs_that_use_every_core_run_at_once() {
    let build = Needs {
        all_cores: true,
        ..memory(2)
    };
    let running = [runs("a", build.clone()), runs("b", build.clone())];
    let third = asks("c", 0, build);
    waits(
        &ledger(&running, &[]),
        &readings(),
        &third,
        Limit::Cores,
        false,
    );
    grants(&ledger(&running[..1], &[]), &readings(), &third);
    grants(
        &ledger(&running, &[]),
        &readings(),
        &asks("d", 0, memory(2)),
    );
}

#[test]
fn a_model_that_touches_more_than_it_holds_runs_beside_two_builds() {
    let build = Needs {
        all_cores: true,
        ..memory(4)
    };
    let running = [runs("a", build.clone()), runs("b", build)];
    let model = Needs {
        hold: 4 * GIB,
        ceiling: 16 * GIB,
        ..memory(0)
    };
    let as_one_number = asks("model", 0, memory(16));
    let as_two = asks("model", 0, model);
    let read = all_held(&running);
    waits(
        &ledger(&running, &[]),
        &read,
        &as_one_number,
        Limit::Pool,
        false,
    );
    grants(&ledger(&running, &[]), &read, &as_two);
}

#[test]
fn a_build_reserves_what_its_kind_held_not_the_8_it_asked_for() {
    // The case of srv-xtkn: 6 reserved by a job that uses 1.1, 8 asked.
    let running = [runs("play", memory(6)), runs("scope", memory(6))];
    let mut read = readings();
    read.held.insert("play".into(), GIB);
    read.held.insert("scope".into(), GIB);
    let declared = asks("build", 0, memory(8));
    waits(&ledger(&running, &[]), &read, &declared, Limit::Pool, false);
    let measured = Needs {
        hold: 2 * GIB,
        ..memory(8)
    };
    grants(&ledger(&running, &[]), &read, &asks("build", 0, measured));
}
