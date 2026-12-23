//! A job that has room asks for other room: the arithmetic of each limit, who
//! may wait with room in hand, and both by property. The random cases come
//! from fixed seeds, so a run repeats.

use std::collections::BTreeMap;

use ahjo_admission::*;

const GIB: u64 = 1 << 30;
const MINUTE: u64 = 60_000;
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

fn holds(gib: u64) -> Needs {
    Needs {
        hold: gib * GIB,
        ceiling: 16 * GIB,
        windows: 0,
        card: None,
        all_cores: false,
    }
}

fn with_card(gib: u64, card: u64) -> Needs {
    Needs {
        card: Some(CardNeed::Memory(card * GIB)),
        ..holds(gib)
    }
}

fn runs(id: &str, needs: Needs) -> Granted {
    Granted {
        id: id.into(),
        granted_at: NOW - 30 * MINUTE,
        needs,
    }
}

fn request(id: &str, minutes_ago: u64, needs: Needs, is_change: bool) -> Request {
    Request {
        id: id.into(),
        class: Class::Agent,
        asked_at: NOW - minutes_ago * MINUTE,
        repeated_at: NOW,
        needs,
        is_change,
    }
}

/// `id`, which has room, asks to have `needs` instead.
fn changes(id: &str, minutes_ago: u64, needs: Needs) -> Request {
    request(id, minutes_ago, needs, true)
}

fn asks(id: &str, minutes_ago: u64, needs: Needs) -> Request {
    request(id, minutes_ago, needs, false)
}

fn ledger(granted: &[Granted], waiting: &[Request]) -> Ledger {
    Ledger {
        granted: granted.to_vec(),
        waiting: waiting.to_vec(),
        card_shared: 13 * GIB,
        ..Ledger::default()
    }
}

/// 26 GiB of WSL are free beside no job, and each job holds what `held` says,
/// in GiB, or nothing.
fn readings(granted: &[Granted], held: &[(&str, u64)]) -> Readings {
    let of = |id: &str| held.iter().find(|(job, _)| *job == id);
    let held: BTreeMap<String, u64> = granted
        .iter()
        .map(|job| (job.id.clone(), of(&job.id).map_or(0, |(_, gib)| gib * GIB)))
        .collect();
    Readings {
        wsl_available: Some(26 * GIB - held.values().sum::<u64>()),
        held,
        pool_other: Some(0),
        windows_available: Some(12 * GIB),
        card_total: Some(16 * GIB),
        card_free: Some(14 * GIB),
        ..Readings::default()
    }
}

fn answer(ledger: &Ledger, readings: &Readings, request: &Request) -> Answer {
    decide(ledger, readings, &settings(), request, NOW)
}

#[track_caller]
fn grants(ledger: &Ledger, readings: &Readings, request: &Request) {
    let answer = answer(ledger, readings, request);
    assert!(matches!(answer, Answer::Grant { .. }), "{answer:?}");
}

/// The limit, what is needed and what there is, in GiB.
#[track_caller]
fn waits(ledger: &Ledger, readings: &Readings, request: &Request) -> (Limit, u64, Option<u64>) {
    match answer(ledger, readings, request) {
        Answer::Wait { short, .. } => (
            short.limit,
            short.needed / GIB,
            short.available.map(|bytes| bytes / GIB),
        ),
        other => panic!("{other:?}"),
    }
}

#[track_caller]
fn refuses(ledger: &Ledger, readings: &Readings, request: &Request) -> (Limit, Refused) {
    match answer(ledger, readings, request) {
        Answer::Refuse(short, why) => (short.limit, why),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_change_for_no_more_is_granted_whatever_the_machine_says() {
    let jobs = [runs("a", with_card(8, 6)), runs("b", with_card(8, 7))];
    let mut now = ledger(&jobs, &[asks("old", 60, holds(16))]);
    now.card_reserved = Some(CardNeed::Whole);
    let nothing_answers = Readings::default();
    for less in [with_card(8, 6), with_card(2, 6), with_card(8, 1), holds(3)] {
        grants(&now, &nothing_answers, &changes("a", 0, less));
    }
    // One less and one more is a request for more.
    let mixed = changes("a", 0, with_card(9, 1));
    assert_eq!(waits(&now, &nothing_answers, &mixed).0, Limit::Pool);
}

/// 16 in all. What the job holds is in the pool's count at the larger of the
/// two, so only what comes on top of that is asked for.
#[test]
fn the_pool_counts_what_a_job_has_once() {
    let jobs = [runs("a", holds(6)), runs("b", holds(6))];
    let now = ledger(&jobs, &[]);
    for held in [0, 3, 6] {
        let read = readings(&jobs, &[("a", held), ("b", held)]);
        grants(&now, &read, &changes("a", 0, holds(10)));
        let over = changes("a", 0, holds(11));
        assert_eq!(waits(&now, &read, &over), (Limit::Pool, 5, Some(4)));
    }
    // It has outgrown its 6 by 3, which others have no use of already.
    let read = readings(&jobs, &[("a", 9), ("b", 6)]);
    grants(&now, &read, &changes("a", 0, holds(10)));
    let over = changes("a", 0, holds(11));
    assert_eq!(waits(&now, &read, &over), (Limit::Pool, 2, Some(1)));
}

/// WSL has 13 free at first, of which 8 stay so.
#[test]
fn what_a_job_holds_is_missing_from_free_memory_already() {
    let jobs = [runs("a", holds(4))];
    let now = ledger(&jobs, &[]);
    for held in [0, 2, 4] {
        let mut read = readings(&jobs, &[("a", held)]);
        read.wsl_available = Some((13 - held) * GIB);
        grants(&now, &read, &changes("a", 0, holds(5)));
        let answer = answer(&now, &read, &changes("a", 0, holds(6)));
        assert!(
            matches!(
                answer,
                Answer::Refuse(
                    Shortfall {
                        limit: Limit::WslFloor,
                        ..
                    },
                    Refused::DoesNotFitAlone
                )
            ),
            "{held}: {answer:?}"
        );
    }
}

#[test]
fn the_card_is_asked_for_what_a_change_adds() {
    let jobs = [runs("a", with_card(1, 4)), runs("b", with_card(1, 5))];
    let now = ledger(&jobs, &[]);
    let mut read = readings(&jobs, &[]);
    // Both have taken their part of 14.
    read.card_free = Some(5 * GIB);
    grants(&now, &read, &changes("a", 0, with_card(1, 8)));
    let over = changes("a", 0, with_card(1, 9));
    assert_eq!(waits(&now, &read, &over), (Limit::Card, 5, Some(4)));

    // One that had none comes to the card as a new job does.
    let jobs = [runs("a", holds(1)), runs("b", with_card(1, 5))];
    let now = ledger(&jobs, &[]);
    let read = readings(&jobs, &[]);
    grants(&now, &read, &changes("a", 0, with_card(1, 8)));
    let over = changes("a", 0, with_card(1, 9));
    assert_eq!(waits(&now, &read, &over), (Limit::Card, 9, Some(8)));
    let empty = [runs("a", holds(1))];
    let first = changes("a", 0, with_card(1, 8));
    let shared = Answer::Grant {
        card_shared: Some(14 * GIB - GIB / 2),
    };
    let now = ledger(&empty, &[]);
    assert_eq!(answer(&now, &readings(&empty, &[]), &first), shared);
    let above = changes("a", 0, with_card(1, 16));
    let read = readings(&empty, &[]);
    assert_eq!(
        refuses(&now, &read, &above),
        (Limit::Card, Refused::AboveMachine)
    );
}

#[test]
fn a_job_with_the_whole_card_keeps_part_of_it() {
    let whole = Needs {
        card: Some(CardNeed::Whole),
        ..holds(1)
    };
    let jobs = [runs("a", whole)];
    let now = ledger(&jobs, &[]);
    grants(
        &now,
        &Readings::default(),
        &changes("a", 0, with_card(1, 13)),
    );
    let read = readings(&jobs, &[]);
    assert_eq!(
        refuses(&now, &read, &changes("a", 0, with_card(1, 14))).0,
        Limit::Card
    );
}

#[test]
fn windows_and_the_cores_are_as_they_were() {
    let needs = Needs {
        windows: 20 * GIB,
        all_cores: true,
        ..holds(4)
    };
    let jobs = [runs("a", needs.clone()), runs("b", needs.clone())];
    let now = ledger(&jobs, &[]);
    let more = changes(
        "a",
        0,
        Needs {
            hold: 6 * GIB,
            ..needs
        },
    );
    let mut read = readings(&jobs, &[]);
    grants(&now, &read, &more);
    // What the user's own programs take of Windows is waited for.
    read.windows_available = Some(3 * GIB);
    assert_eq!(waits(&now, &read, &more), (Limit::WindowsFloor, 4, Some(3)));
}

#[test]
fn a_change_that_would_not_fit_alone_is_refused_at_once() {
    let jobs = [runs("a", with_card(4, 2)), runs("b", with_card(4, 2))];
    let mut now = ledger(&jobs, &[]);
    let read = readings(&jobs, &[]);
    now.card_reserved = Some(CardNeed::Memory(8 * GIB));
    let more = changes("a", 0, with_card(4, 8));
    assert_eq!(
        refuses(&now, &read, &more),
        (Limit::Card, Refused::DoesNotFitAlone)
    );
    // A new request waits for what the user keeps.
    waits(&now, &read, &asks("c", 60, with_card(4, 8)));
}

#[test]
fn a_reading_that_does_not_answer_neither_grants_a_change_nor_refuses_it() {
    let jobs = [runs("a", with_card(4, 2)), runs("b", with_card(4, 2))];
    let now = ledger(&jobs, &[]);
    let more = changes("a", 0, with_card(5, 3));
    type Silence = fn(&mut Readings);
    let silent: [(Limit, Silence); 6] = [
        (Limit::Pool, |read| read.pool_other = None),
        (Limit::Pool, |read| read.held.retain(|id, _| id != "a")),
        (Limit::Pool, |read| read.held.retain(|id, _| id != "b")),
        (Limit::WslFloor, |read| read.wsl_available = None),
        (Limit::WindowsFloor, |read| read.windows_available = None),
        (Limit::Card, |read| read.card_free = None),
    ];
    for (limit, silence) in silent {
        let mut read = readings(&jobs, &[]);
        silence(&mut read);
        let (short, _, available) = waits(&now, &read, &more);
        assert_eq!((short, available), (limit, None));
    }
}

/// 16 in all: 6 and 6 leave room for one to have 10, and 8 and 8 for none.
#[test]
fn of_two_that_wait_for_each_other_the_later_is_refused() {
    let jobs = [runs("a", holds(6)), runs("b", holds(6))];
    let read = readings(&jobs, &[]);
    grants(&ledger(&jobs, &[]), &read, &changes("a", 0, holds(10)));
    let jobs = [runs("a", holds(10)), runs("b", holds(6))];
    let read = readings(&jobs, &[]);
    waits(&ledger(&jobs, &[]), &read, &changes("b", 0, holds(10)));

    let jobs = [runs("a", holds(8)), runs("b", holds(8))];
    let read = readings(&jobs, &[]);
    let (first, second) = (changes("a", 2, holds(10)), changes("b", 1, holds(10)));
    waits(&ledger(&jobs, &[]), &read, &first);
    let both = ledger(&jobs, &[first.clone(), second.clone()]);
    assert_eq!(
        refuses(&both, &read, &second),
        (Limit::Pool, Refused::WaitsForEachOther)
    );
    // The first was let wait, and that it is asked again changes nothing.
    waits(&both, &read, &first);
    // With the other's 8 it would fit, were that to end for sure.
    let alone = ledger(&jobs, &[]);
    waits(&alone, &read, &second);
}

/// A new request for all 16 is old. While no job waits for more, all of them
/// end and room is kept; one that does wait has the very room it needs.
#[test]
fn no_room_is_kept_that_a_waiting_change_would_have_to_end_for() {
    let jobs = [runs("a", holds(4)), runs("b", holds(6))];
    let read = readings(&jobs, &[]);
    let old = asks("old", 60, holds(16));
    let small = asks("small", 0, holds(2));
    let change = changes("a", 1, holds(12));
    let behind = |now: &Ledger, request| {
        matches!(
            answer(now, &read, request),
            Answer::Wait {
                behind_another: true,
                ..
            }
        )
    };
    assert!(behind(&ledger(&jobs, std::slice::from_ref(&old)), &small));
    let now = ledger(&jobs, &[old.clone(), change]);
    grants(&now, &read, &small);
    // Nor does the change wait behind it.
    let fits = changes("a", 0, holds(8));
    grants(&ledger(&jobs, std::slice::from_ref(&old)), &read, &fits);
    // It is told to wait on all the same: the change is answered in time.
    waits(&now, &read, &old);
    // One that fits beside the job that waits keeps its room.
    let modest = asks("old", 60, holds(11));
    let now = ledger(&jobs, &[modest, changes("a", 1, holds(12))]);
    assert!(behind(&now, &small));
}

/// A repeatable stream of numbers (splitmix64).
struct Random(u64);

impl Random {
    fn below(&mut self, most: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % most
    }

    /// Of half GiB, below `most` of them.
    fn halves(&mut self, most: u64) -> u64 {
        self.below(most) * GIB / 2
    }
}

/// A machine whose jobs hold what they please of what they have.
struct World {
    random: Random,
    now: u64,
    ledger: Ledger,
    /// What each job holds, and has taken of the card.
    taken: BTreeMap<String, (u64, u64)>,
    /// WSL's free memory and the card's, beside no job.
    wsl: u64,
    card: u64,
    asked: u64,
    /// How often a change was granted, one of them after a wait, and refused
    /// for another that waits.
    met: [u32; 3],
}

impl World {
    fn new(seed: u64) -> World {
        let mut random = Random(seed);
        World {
            now: NOW,
            ledger: Ledger::default(),
            taken: BTreeMap::new(),
            wsl: 18 * GIB + random.halves(16),
            card: 8 * GIB + random.halves(16),
            asked: 0,
            met: [0; 3],
            random,
        }
    }

    fn readings(&self) -> Readings {
        let held = self.taken.iter().map(|(id, (held, _))| (id.clone(), *held));
        let (held_by_all, card_by_all) = self
            .taken
            .values()
            .fold((0, 0), |(held, card), job| (held + job.0, card + job.1));
        Readings {
            held: held.collect(),
            pool_other: Some(0),
            wsl_available: Some(self.wsl - held_by_all),
            windows_available: Some(12 * GIB),
            windows_total: Some(32 * GIB),
            has_no_windows: false,
            card_total: Some(16 * GIB),
            card_free: Some(self.card - card_by_all),
        }
    }

    fn needs(&mut self) -> Needs {
        let card = match self.random.below(8) {
            0 => Some(CardNeed::Whole),
            1..4 => Some(CardNeed::Memory(GIB / 2 + self.random.halves(20))),
            _ => None,
        };
        let hold = self.random.halves(26);
        Needs {
            hold,
            ceiling: 16 * GIB,
            windows: 0,
            card,
            all_cores: self.random.below(4) == 0,
        }
    }

    fn waits_for_a_change(&self, id: &str) -> bool {
        let mut waiting = self.ledger.waiting.iter();
        waiting.any(|other| other.is_change && other.id == id)
    }

    fn one_that_runs(&mut self, but: impl Fn(&World, &str) -> bool) -> Option<Granted> {
        let jobs = self.ledger.granted.iter();
        let jobs: Vec<Granted> = jobs.filter(|job| !but(self, &job.id)).cloned().collect();
        let at = self.random.below(jobs.len().max(1) as u64) as usize;
        jobs.get(at).cloned()
    }

    fn ask(&mut self, id: String, needs: Needs, is_change: bool) {
        // Two that ask in the same millisecond go by their names.
        self.now += 1;
        let class = match self.random.below(3) {
            0 => Class::User,
            1 => Class::Agent,
            _ => Class::CanWait,
        };
        let request = Request {
            id,
            class,
            asked_at: self.now,
            repeated_at: self.now,
            needs,
            is_change,
        };
        self.ledger.waiting.push(request.clone());
        self.answer(&request, true);
    }

    fn ends(&mut self, id: &str) {
        self.ledger.granted.retain(|job| job.id != id);
        let is_its_change = |other: &Request| other.is_change && other.id == id;
        self.ledger.waiting.retain(|other| !is_its_change(other));
        self.taken.remove(id);
    }

    /// Asks for all that wait again, until none of them gets an answer.
    fn answer_all(&mut self) {
        loop {
            for waiting in &mut self.ledger.waiting {
                waiting.repeated_at = self.now;
            }
            let waiting = self.ledger.waiting.clone();
            let answered = waiting.iter().filter(|request| self.answer(request, false));
            if answered.count() == 0 {
                return;
            }
        }
    }

    /// Whether the request got an answer.
    fn answer(&mut self, request: &Request, is_new: bool) -> bool {
        let answer = decide(
            &self.ledger,
            &self.readings(),
            &settings(),
            request,
            self.now,
        );
        let is_it =
            |other: &Request| (&other.id, other.is_change) == (&request.id, request.is_change);
        match answer {
            Answer::Wait { .. } => return false,
            Answer::Refuse(short, why) => {
                assert!(
                    is_new || !request.is_change,
                    "a change was let wait and then refused: {request:?} {short:?} {why:?}"
                );
                self.met[2] += u32::from(why == Refused::WaitsForEachOther);
                self.ledger.waiting.retain(|other| !is_it(other));
            }
            Answer::Grant { card_shared } => {
                self.ledger.waiting.retain(|other| !is_it(other));
                self.ledger.card_shared = card_shared.unwrap_or(self.ledger.card_shared);
                if request.is_change {
                    self.met[usize::from(!is_new)] += 1;
                    let mut jobs = self.ledger.granted.iter_mut();
                    let job = jobs.find(|job| job.id == request.id).unwrap();
                    job.needs = request.needs.clone();
                } else {
                    self.ledger.granted.push(Granted {
                        id: request.id.clone(),
                        granted_at: self.now,
                        needs: request.needs.clone(),
                    });
                }
                self.takes(&request.id);
                self.is_within_the_limits(request);
            }
        }
        true
    }

    /// The job lets go of what it no longer has, and takes some of the rest.
    fn takes(&mut self, id: &str) {
        let mut jobs = self.ledger.granted.iter();
        let needs = jobs.find(|job| job.id == id).unwrap().needs.clone();
        let card = match needs.card {
            Some(CardNeed::Memory(memory)) => memory,
            Some(CardNeed::Whole) => self.ledger.card_shared,
            None => 0,
        };
        let mut part = |of: u64| of / 4 * self.random.below(5);
        let taken = (part(needs.hold), part(card));
        self.taken.insert(id.to_owned(), taken);
    }

    /// Should every job take all it has, each limit still holds.
    fn is_within_the_limits(&self, last: &Request) {
        let jobs = &self.ledger.granted;
        let settings = settings();
        let hold: u64 = jobs.iter().map(|job| job.needs.hold).sum();
        assert!(hold <= settings.pool, "the pool, after {last:?}: {jobs:?}");
        assert!(
            hold + settings.wsl_floor <= self.wsl,
            "WSL's floor, after {last:?}: {jobs:?}"
        );
        let cards: Vec<CardNeed> = jobs.iter().filter_map(|job| job.needs.card).collect();
        let shared: u64 = cards
            .iter()
            .map(|card| match card {
                CardNeed::Memory(memory) => *memory,
                CardNeed::Whole => 0,
            })
            .sum();
        assert!(
            cards.is_empty() || shared + settings.card_headroom <= self.card,
            "the card, after {last:?}: {jobs:?}"
        );
        assert!(
            cards.len() < 2 || !cards.contains(&CardNeed::Whole),
            "the whole card, after {last:?}: {jobs:?}"
        );
    }

    fn step(&mut self) {
        self.now += self.random.below(4) * MINUTE;
        match self.random.below(6) {
            0 | 1 => {
                self.asked += 1;
                let needs = self.needs();
                self.ask(format!("job-{}", self.asked), needs, false);
            }
            2 | 3 => {
                let Some(job) = self.one_that_runs(World::waits_for_a_change) else {
                    return;
                };
                let asked = self.needs();
                let needs = Needs {
                    hold: asked.hold,
                    // The command offers no change to the whole card.
                    card: match asked.card {
                        Some(CardNeed::Whole) => job.needs.card,
                        card => card,
                    },
                    ..job.needs
                };
                self.ask(job.id, needs, true);
            }
            4 => {
                if let Some(job) = self.one_that_runs(|_, _| false) {
                    self.ends(&job.id);
                }
            }
            _ => {
                if let Some(job) = self.one_that_runs(|_, _| false) {
                    self.takes(&job.id);
                }
            }
        }
        self.answer_all();
    }
}

/// Whatever is asked, changed and ended in whatever order, no limit is
/// passed; and once nobody asks for more, ending only jobs that wait for
/// nothing brings everyone who waits to an answer.
#[test]
fn changes_never_pass_a_limit_and_never_wait_for_each_other_for_ever() {
    let mut met = [0; 3];
    for seed in 0..600 {
        let mut world = World::new(seed);
        for _ in 0..60 {
            world.step();
        }
        while !world.ledger.waiting.is_empty() {
            world.now += 11 * MINUTE;
            world.answer_all();
            match world.one_that_runs(World::waits_for_a_change) {
                Some(job) => world.ends(&job.id),
                None => assert!(
                    world.ledger.waiting.is_empty(),
                    "seed {seed}: nobody is left to end: {:?}",
                    world.ledger
                ),
            }
        }
        met = std::array::from_fn(|at| met[at] + world.met[at]);
    }
    // Each of them was met, often.
    assert!(met.iter().all(|times| *times > 100), "{met:?}");
}
