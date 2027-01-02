//! Runs that help another one: whose they are, what they may use, and what stays of them.

use std::sync::mpsc::channel;

use lemma::connect::Connection as Joined;
use lemma::engine::{Ask, Done};
use lemma::helper::{Consent, Delegation, Lead, Sight, Team};
use lemma::provider::Traits;
use lemma::store::Reopened;
use lemma::store::helpers::{Helper, Hire, Role, State};

use super::*;

const TASK: Hire<'static> = Hire {
    role: Role::Explorer,
    task: "Look for a counterexample.",
    prompt: "Is every such number prime?",
    grants: "{}",
    revision: 0,
    candidate: None,
    after: None,
};

fn employ(store: &mut Store, lead: &Owned, hire: &Hire<'_>) -> Result<(Helper, Owned), Refusal> {
    let mut history = Conversation::default();
    let work = Work::begin(&mut history, hire.prompt.into(), None, false);
    store.employ(lead, hire, &history, &work)
}

/// A question that somebody works on, with somebody who helps.
fn two(world: &World, store: &mut Store) -> (Saved, Run, Owned, Helper, Owned) {
    let (saved, run, lead, _, _) = world.accept(store, None, "question", false).unwrap();
    let (helper, own) = employ(store, &lead, &TASK).unwrap();
    (saved, run, lead, helper, own)
}

fn sends(number: u32, worst: Option<i64>) -> engine::Dispatch {
    engine::Dispatch { number, attempt: 1, amendments: 0, worst, prices: worst.map(|_| "2026-12"), web: Web::Off }
}

/// Keeps one step of a run.
fn keep(
    store: &mut Store,
    owned: &Owned,
    sends: Option<engine::Dispatch>,
    settled: Option<&engine::Settled>,
    ends: Option<store::End<'_>>,
) -> Result<i64, Refusal> {
    let (history, work) = (Conversation::default(), Work::default());
    let change = store::Change {
        items: &[],
        mood: history.mood,
        frame: &history.frame,
        work: &work,
        deadline: owned.deadline,
        now: owned.since,
        active: 0,
        settled,
        sends,
        ends,
        told: &[],
    };
    store.keep(owned, &change, &[])
}

/// Pauses a question and its helper, and then goes on with it.
fn paused(store: &mut Store, saved: &Saved, lead: &Owned, own: &Owned, effort: Option<&str>) -> Reopened {
    store.pause(own, "held").unwrap();
    store.pause(lead, "held").unwrap();
    let run = store.latest(saved).unwrap().unwrap();
    store.extend(&run, saved, None, effort, None, &More::default()).unwrap()
}

/// Everybody who works on a question, before whoever leads does anything.
struct Bench {
    team: Team,
    store: Arc<Mutex<Store>>,
    control: Arc<Control>,
}

/// Whoever helps gets this model and this payer. If somebody has helped before, this returns once nobody does any more.
fn bench(
    store: Store,
    owned: Owned,
    limits: &Limits,
    script: Script,
    (payer, delegation): (&'static str, Delegation),
) -> Bench {
    let held = store.hold("somewhere").unwrap();
    let store = Arc::new(Mutex::new(store));
    let recorder = Recorder::new(store.clone(), owned, &held, Arc::new(Instant::now), Arc::default());
    let recorder = Arc::new(recorder);
    let control = Arc::new(recorder.control(false, limits, Vec::new()));
    let script = Mutex::new(Some(script));
    let connect = move || {
        Some(Joined {
            name: "M 1".into(),
            label: "M 1".into(),
            auth: None,
            payer: None,
            party: Some(party(payer)),
            effort: None,
            rejected_effort: None,
            traits: Traits { tools: true, ..Traits::default() },
            unpriced: None,
            native: Err("native_unavailable"),
            suggestion: "",
            provider: Box::new(script.lock().unwrap().take()?),
            checker: None,
        })
    };
    let (sender, over) = channel();
    let tell = move |sight: Option<&Sight>| {
        if sight.is_none() {
            let _ = sender.send(());
        }
    };
    let lead = Lead {
        consent: Arc::new(Consent::new(delegation)),
        store: store.clone(),
        owned,
        held,
        recorder,
        control: control.clone(),
        clock: Arc::new(Instant::now),
        connect: Arc::new(connect),
        compute: None,
        is_attended: true,
        tell: Arc::new(tell),
    };
    let team = Team::new(lead).unwrap();
    if team.sight().is_some() {
        over.recv_timeout(support::PATIENCE).expect("nobody helps any more");
    }
    Bench { team, store, control }
}

fn go_on(store: Store, again: &Reopened, script: Script) -> Bench {
    bench(store, again.owned, &again.limits, script, (ADA, Delegation::Auto))
}

fn answered() -> Option<store::End<'static>> {
    Some(store::End { status: Status::Finished, reason: "answered", code: None, detail: None, evidence: None })
}

#[test]
fn whoever_helps_belongs_to_one_question_and_has_nothing_of_its_own() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, helper, own) = two(&world, &mut store);
    // It is with the same payer, provider and model, and its time is that of the question.
    assert_eq!((&helper.conversation.party, &helper.run.payer), (&saved.party, &run.payer));
    assert_eq!((own.deadline, helper.run.limits.requests), (lead.deadline, LIMITS.requests));
    assert_eq!((helper.number, helper.role, helper.ended, helper.is_told), (1, Role::Explorer, None, false));
    // Nobody finds its conversation, and nobody can take it for one of theirs.
    let list: Vec<_> = store.list(None, None, 9).unwrap().into_iter().map(|saved| saved.id).collect();
    assert_eq!(list, std::slice::from_ref(&saved.id));
    assert_eq!(store.find(&helper.conversation.id).err(), Some("unknown_conversation"));
    // One at a time, and nobody helps a helper.
    assert_eq!(employ(&mut store, &lead, &TASK).err(), Some("helper_busy"));
    assert_eq!(employ(&mut store, &own, &TASK).err(), Some("helper_depth"));
    keep(&mut store, &own, None, None, answered()).unwrap();
    let (second, own) = employ(&mut store, &lead, &TASK).unwrap();
    assert_eq!(second.number, 2);
    // Whoever was replaced has nobody to help, and neither has somebody whose question is over.
    let other = world.open().run(&run.id).unwrap();
    assert_eq!(other.id, run.id);
    keep(&mut store, &own, None, None, answered()).unwrap();
    keep(&mut store, &lead, None, None, answered()).unwrap();
    assert_eq!(employ(&mut store, &lead, &TASK).err(), Some("superseded"));
    assert_eq!(store.helpers(run.key).unwrap().iter().filter(|helper| helper.ended.is_some()).count(), 2);
}

#[test]
fn an_answer_is_looked_at_once_and_once_more() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (_, _, lead, _, _) = world.accept(&mut store, None, "question", false).unwrap();
    let mut before: Option<Helper> = None;
    for _ in 0..store::helpers::REVIEWS {
        let hire = Hire { role: Role::Reviewer, after: before.as_ref(), ..TASK };
        let (helper, own) = employ(&mut store, &lead, &hire).unwrap();
        // Whoever goes on from what it knows stays in its conversation.
        assert!(before.is_none_or(|before| before.conversation.id == helper.conversation.id));
        keep(&mut store, &own, None, None, answered()).unwrap();
        before = Some(helper);
    }
    assert_eq!(employ(&mut store, &lead, &Hire { role: Role::Reviewer, ..TASK }).err(), Some("reviews_used"));
    // An explorer is somebody else, and a stranger's conversation is not for anybody here.
    let hire = Hire { after: before.as_ref(), ..TASK };
    assert_eq!(employ(&mut store, &lead, &hire).err(), Some("unknown_helper"));
    let (_, _, other, _, _) = world.accept(&mut store, None, "another question", false).unwrap();
    let hire = Hire { role: Role::Reviewer, after: before.as_ref(), ..TASK };
    assert_eq!(employ(&mut store, &other, &hire).err(), Some("unknown_helper"));
}

/// Two that work on one question ask at the same time, each with a connection of its own like another process.
fn race(limits: Limits, worst: Option<i64>) -> (usize, Vec<Refusal>) {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (_, run, lead, _, own) = two(&world, &mut store);
    // Without a count, the number that an earlier version would go by says nothing.
    let sql = "UPDATE run SET max_requests = coalesce(?1, 1), unlimited = ?1 IS NULL, cap = ?2 WHERE key = ?3";
    world.look().execute(sql, params![limits.requests, limits.cost, run.key]).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let ends: Vec<_> = std::thread::scope(|scope| {
        let ask = |owned: Owned| {
            let mut store = world.open();
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                keep(&mut store, &owned, Some(sends(1, worst)), None, None)
            })
        };
        [ask(lead), ask(own)].map(|thread| thread.join().unwrap()).into()
    });
    let refused = ends.iter().filter_map(|end| end.err()).collect();
    (ends.iter().filter(|end| end.is_ok()).count(), refused)
}

#[test]
fn two_that_ask_at_once_never_both_get_the_last_of_it() {
    for _ in 0..25 {
        assert_eq!(race(Limits { requests: Some(1), ..LIMITS }, None), (1, vec!["request_limit"]));
        assert_eq!(race(Limits { cost: Some(150), ..LIMITS }, Some(100)), (1, vec!["cost_limit"]));
        assert_eq!(race(Limits { requests: Some(2), cost: Some(200), ..LIMITS }, Some(100)), (2, Vec::new()));
        assert_eq!(race(Limits { requests: None, ..LIMITS }, None), (2, Vec::new()));
    }
}

#[test]
fn what_a_helper_uses_counts_for_the_question() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, helper, own) = two(&world, &mut store);
    let used = |number, cost| engine::Settled { number, usage: usage(10, 2), cost, ..engine::Settled::default() };
    let sql = "UPDATE run SET max_requests = 4, cap = 1000 WHERE key = ?1";
    world.look().execute(sql, [run.key]).unwrap();
    keep(&mut store, &lead, Some(sends(1, Some(300))), None, None).unwrap();
    keep(&mut store, &own, Some(sends(1, Some(500))), None, None).unwrap();
    // What is on its way counts at its worst, whoever has sent it.
    assert_eq!(keep(&mut store, &lead, Some(sends(2, Some(201))), None, None), Err("cost_limit"));
    keep(&mut store, &own, None, Some(&used(1, Some(50))), None).unwrap();
    keep(&mut store, &lead, None, Some(&used(1, Some(100))), None).unwrap();
    let all = store.spent(&saved, Some(&run)).unwrap();
    assert_eq!((all.runs, all.requests, all.cost, all.input, all.reserved), (1, 2, 150, 20, 0));
    assert_eq!(store.spent(&saved, None).unwrap(), all);
    let its = store.spent_by(&helper).unwrap();
    assert_eq!((its.runs, its.requests, its.cost, its.input), (1, 1, 50, 10));
    // One whose end nobody knows keeps what it has reserved, and gives nobody anything back.
    keep(&mut store, &own, Some(sends(2, Some(400))), None, None).unwrap();
    let unknown = engine::Settled { number: 2, fate: Some(Fate::Unknown), ..engine::Settled::default() };
    keep(&mut store, &own, None, Some(&unknown), None).unwrap();
    assert_eq!(keep(&mut store, &lead, Some(sends(2, Some(451))), None, None), Err("cost_limit"));
    keep(&mut store, &lead, Some(sends(2, Some(450))), None, None).unwrap();
    assert_eq!(keep(&mut store, &own, Some(sends(3, Some(0))), None, None), Err("request_limit"));
    assert_eq!(store.shares(&saved).unwrap().len(), 1);
}

#[test]
fn more_for_a_question_begins_with_what_everybody_has_used() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, _, own) = two(&world, &mut store);
    let limit = |requests: u32, cap: i64| {
        let sql = "UPDATE run SET max_requests = ?2, cap = ?3 WHERE key = ?1";
        world.look().execute(sql, (run.key, requests, cap)).unwrap();
    };
    limit(3, 1000);
    for (owned, number) in [(&lead, 1), (&own, 1), (&own, 2)] {
        keep(&mut store, owned, Some(sends(number, Some(100))), None, None).unwrap();
        let settled = engine::Settled { number, usage: usage(1, 1), cost: Some(100), ..engine::Settled::default() };
        keep(&mut store, owned, None, Some(&settled), None).unwrap();
    }
    keep(&mut store, &own, None, None, answered()).unwrap();
    let paused =
        store::End { status: Status::Paused, reason: "limit", code: Some("requests"), detail: None, evidence: None };
    keep(&mut store, &lead, None, None, Some(paused)).unwrap();
    // Even if somebody has lowered the limits to less than that.
    limit(1, 50);
    let run = store.run(&run.id).unwrap();
    let more = More { requests: Some(Count::Of(2)), cost: Some(40), time: None };
    let limits = store.extend(&run, &saved, None, None, None, &more).unwrap().limits;
    assert_eq!((limits.requests, limits.cost), (Some(5), Some(340)));
}

#[test]
fn a_process_that_dies_leaves_nobody_at_work() {
    for is_sent in [false, true] {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (saved, run, lead, helper, own) = two(&world, &mut store);
        keep(&mut store, &lead, Some(sends(1, None)), None, None).unwrap();
        let settled = engine::Settled { number: 1, usage: usage(1, 1), ..engine::Settled::default() };
        keep(&mut store, &lead, None, Some(&settled), None).unwrap();
        if is_sent {
            keep(&mut store, &own, Some(sends(1, None)), None, None).unwrap();
        }
        drop(store);
        let mut store = world.open();
        recover(&mut store, &saved).unwrap();
        // The question waits for somebody. Its helper has ended, and what it has sent has no known end.
        assert_eq!(store.latest(&saved).unwrap().unwrap().status, Status::Paused);
        let after = &store.helpers(run.key).unwrap()[0];
        let code = is_sent.then_some("request_unresolved");
        assert_eq!((after.run.status, after.run.reason.as_deref()), (Status::Finished, Some("interrupted")));
        assert_eq!((after.run.code.as_deref(), after.ended.is_some(), after.is_told), (code, true, false));
        assert_eq!(store.spent(&saved, Some(&run)).unwrap().unresolved, i64::from(is_sent));
        // Whoever worked for the process before changes nothing any more.
        assert_eq!(keep(&mut store, &own, Some(sends(2, None)), None, None), Err("superseded"));
        assert_eq!(store.rejoin(&helper, &lead, None).err(), Some("not_paused"));
        // Looking at it again changes nothing.
        recover(&mut store, &saved).unwrap();
        assert_eq!(store.helpers(run.key).unwrap().len(), 1);
    }
}

#[test]
fn a_question_that_is_over_has_nobody_at_work() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, _, own) = two(&world, &mut store);
    keep(&mut store, &own, Some(sends(1, None)), None, None).unwrap();
    keep(&mut store, &lead, None, None, answered()).unwrap();
    let after = &store.helpers(run.key).unwrap()[0];
    assert_eq!((after.run.status, after.run.reason.as_deref()), (Status::Finished, Some("stopped")));
    assert_eq!(keep(&mut store, &own, None, None, answered()), Err("superseded"));
    // Its request can still cost something, so it does not vanish with the conversation.
    assert_eq!(store.is_deletable(&saved, false), Err("request_unresolved"));
    assert_eq!(store.delete(&saved, true), Ok(1));
    let left = "SELECT (SELECT count(*) FROM conversation) + (SELECT count(*) FROM run) + (SELECT count(*) FROM helper) + \
        (SELECT count(*) FROM dispatch) + (SELECT count(*) FROM item) + (SELECT count(*) FROM event)";
    assert_eq!(world.look().query_row(left, [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(store.remnants(), Ok(1));
}

#[test]
fn whoever_was_paused_goes_on_with_what_the_question_has_by_then() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, _, own) = two(&world, &mut store);
    let held = || {
        Some(store::End { status: Status::Paused, reason: "paused", code: Some("held"), detail: None, evidence: None })
    };
    // A pause that nobody has recovered from yet is no crash.
    keep(&mut store, &own, None, None, held()).unwrap();
    keep(&mut store, &lead, None, None, held()).unwrap();
    drop(store);
    let mut store = world.open();
    recover(&mut store, &saved).unwrap();
    let helper = store.helpers(run.key).unwrap().remove(0);
    assert_eq!((helper.run.status, helper.ended), (Status::Paused, None));
    // Only together with the question, and only for whoever has that by now.
    assert_eq!(store.rejoin(&helper, &lead, None).err(), Some("not_paused"));
    let more = More { requests: Some(Count::Of(5)), time: Some(Duration::from_secs(60)), cost: None };
    let run = store.run(&run.id).unwrap();
    let again = store.extend(&run, &saved, None, None, None, &more).unwrap();
    let joined = store.rejoin(&helper, &again.owned, None).unwrap();
    assert_eq!(
        (joined.limits.requests, joined.owned.deadline),
        (LIMITS.requests.map(|most| most + 5), again.owned.deadline)
    );
    assert!(joined.owned.deadline > lead.deadline);
}

/// The helper is at work again before whoever leads has said what it has used.
#[test]
fn whoever_goes_on_leaves_the_question_enough_for_its_answer() {
    const RATES: Rates = Rates::new(8_000, 400, 10_000, 40_000);
    const DOLLAR: i64 = lemma::price::DOLLAR;
    for (used, reports) in [(1, true), (2, false)] {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (saved, run, lead, helper, own) = two(&world, &mut store);
        let sql = "UPDATE run SET max_requests = 3, cap = ?1 WHERE key = ?2";
        world.look().execute(sql, params![DOLLAR, run.key]).unwrap();
        for number in 1..=used {
            keep(&mut store, &lead, Some(sends(number, Some(DOLLAR / 2))), None, None).unwrap();
            let cost = Some(DOLLAR / 20);
            let settled = engine::Settled { number, usage: usage(1, 1), cost, ..engine::Settled::default() };
            keep(&mut store, &lead, None, Some(&settled), None).unwrap();
        }
        let again = paused(&mut store, &saved, &lead, &own, None);
        let tariff = Some(Tariff { usual: RATES, long: None, regional: 100, search: SEARCH });
        let script = Script { replies: vec![say("FOUND")].into(), tariff, ..Script::default() };
        let Bench { store, control, .. } = go_on(store, &again, script);
        let store = store.lock().unwrap();
        // One request stays for the answer, and as much money as the dearest one so far could have taken, or half of what is
        // left if that is less. Otherwise a dear model could never have help.
        assert_eq!(store.report(&helper).unwrap(), (if reports { "FOUND" } else { "" }.into(), reports), "{used}");
        let most = "SELECT coalesce(max(reserved), 0) FROM dispatch WHERE run = ?1";
        let most: i64 = world.look().query_row(most, [helper.run.key], |row| row.get(0)).unwrap();
        assert!(most <= (DOLLAR - DOLLAR / 20) / 2 && (most > 0) == reports, "{used}: {most}");
        let spent = store.spent(&saved, Some(&run)).unwrap();
        assert_eq!((i64::from(control.requests()), control.progress().1), (spent.requests, spent.cost), "{used}");
    }
}

#[test]
fn whoever_cannot_be_written_down_makes_room_for_somebody_else() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, _, own) = two(&world, &mut store);
    let again = paused(&mut store, &saved, &lead, &own, None);
    // The disk is full, for example.
    let full = "CREATE TRIGGER full BEFORE INSERT ON dispatch BEGIN SELECT RAISE(ABORT, 'full'); END";
    world.look().execute_batch(full).unwrap();
    let Bench { store, .. } = go_on(store, &again, Script::default());
    let mut store = store.lock().unwrap();
    // Whoever leads hears that, and does not wait for anybody who does nothing any more.
    let after = store.helpers(run.key).unwrap().remove(0);
    assert_eq!((after.run.status, after.run.reason.as_deref()), (Status::Finished, Some("failed")));
    assert!(after.ended.is_some() && after.run.code.is_some() && !after.is_told, "{after:?}");
    assert_eq!(employ(&mut store, &again.owned, &TASK).unwrap().0.number, 2);
}

#[test]
fn whoever_goes_on_has_the_effort_that_the_question_has_by_then() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, _, lead, helper, own) = two(&world, &mut store);
    let again = paused(&mut store, &saved, &lead, &own, Some("low"));
    let helper = store.helpers(helper.lead).unwrap().remove(0);
    let own = store.rejoin(&helper, &again.owned, None).unwrap().owned;
    keep(&mut store, &own, Some(sends(1, None)), None, None).unwrap();
    // The request leaves over a connection like the one of the question, so this has to say the same.
    let sql = "SELECT effort FROM dispatch WHERE run = ?1";
    let effort: Option<String> = world.look().query_row(sql, [helper.run.key], |row| row.get(0)).unwrap();
    assert_eq!(effort.as_deref(), Some("low"));
}

/// Nobody knows whether its request has cost anything, so nobody else gets that money.
#[test]
fn what_a_helper_leaves_on_its_way_stays_taken() {
    for dies in [true, false] {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (saved, run, mut lead, helper, own) = two(&world, &mut store);
        world.look().execute("UPDATE run SET cap = 1000 WHERE key = ?1", [run.key]).unwrap();
        keep(&mut store, &own, Some(sends(1, Some(700))), None, None).unwrap();
        if dies {
            drop(store);
            store = world.open();
            recover(&mut store, &saved).unwrap();
            let run = store.run(&run.id).unwrap();
            lead = store.extend(&run, &saved, None, None, None, &More::default()).unwrap().owned;
        } else {
            store.dismiss(&helper, Reason::Stopped, None).unwrap();
        }
        assert_eq!(keep(&mut store, &lead, Some(sends(1, Some(301))), None, None), Err("cost_limit"));
        keep(&mut store, &lead, Some(sends(1, Some(300))), None, None).unwrap();
    }
}

/// Somebody has lowered the limits to less than the two have used. Whatever is added then comes on top of that.
#[test]
fn more_begins_with_what_everybody_has_used() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, lead, _, own) = two(&world, &mut store);
    world.look().execute("UPDATE run SET cap = 1000 WHERE key = ?1", [run.key]).unwrap();
    for (owned, cost) in [(&lead, 300), (&own, 500)] {
        let used = engine::Settled { number: 1, usage: usage(10, 2), cost: Some(cost), ..engine::Settled::default() };
        keep(&mut store, owned, Some(sends(1, Some(cost))), None, None).unwrap();
        keep(&mut store, owned, None, Some(&used), None).unwrap();
        store.pause(owned, "held").unwrap();
    }
    world.look().execute("UPDATE run SET max_requests = 1, cap = 100 WHERE key = ?1", [run.key]).unwrap();
    let run = store.run(&run.id).unwrap();
    let more = More { requests: Some(Count::Of(1)), cost: Some(200), time: None };
    let lead = store.extend(&run, &saved, None, None, None, &more).unwrap().owned;
    assert_eq!(keep(&mut store, &lead, Some(sends(2, Some(201))), None, None), Err("cost_limit"));
    keep(&mut store, &lead, Some(sends(2, Some(200))), None, None).unwrap();
    assert_eq!(keep(&mut store, &lead, Some(sends(3, Some(0))), None, None), Err("request_limit"));
}

/// While a question waits, somebody can choose another account or key, or say that nobody helps any more.
#[test]
fn nobody_goes_on_with_another_payer_or_without_permission() {
    let ways = [("payer-bea", Delegation::Auto, Some("payer_changed")), (ADA, Delegation::Off, None)];
    for (payer, delegation, code) in ways {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (saved, run, lead, _, own) = two(&world, &mut store);
        let again = paused(&mut store, &saved, &lead, &own, None);
        let script = Script { replies: vec![say("FOUND")].into(), ..Script::default() };
        let Bench { store, .. } = bench(store, again.owned, &again.limits, script, (payer, delegation));
        let store = store.lock().unwrap();
        let after = store.helpers(run.key).unwrap().remove(0);
        assert_eq!((after.run.reason.as_deref(), after.run.code.as_deref()), (Some("stopped"), code));
        assert_eq!(store.spent_by(&after).unwrap().requests, 0);
    }
}

#[test]
fn nobody_begins_with_another_payer() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (_, run, lead, _, _) = world.accept(&mut store, None, "question", false).unwrap();
    let script = Script { replies: vec![say("FOUND")].into(), ..Script::default() };
    let Bench { team, store, control } = bench(store, lead, &LIMITS, script, ("payer-bea", Delegation::Auto));
    let call = call("c1", "delegate", r#"{"role":"explorer","task":"Look.","files":[],"stands_alone":false}"#);
    let grant = control.grant();
    let ask = Ask { call: &call, operation: 1, request: 1, origin: None, question: 1, revision: 0, grant };
    let Done::Served(reply) = team.carry_out(&ask, &control) else { panic!("no answer") };
    assert!(reply.failed && reply.output.starts_with("Not done."), "{}", reply.output);
    team.end();
    let store = store.lock().unwrap();
    let after = store.helpers(run.key).unwrap().remove(0);
    assert_eq!((after.run.code.as_deref(), store.spent_by(&after).unwrap().requests), (Some("payer_changed"), 0));
}

#[test]
fn a_result_is_told_once_and_objections_stay() {
    let mut world = World::new(vec![say("It is wrong at n = 4.")]);
    let mut store = world.open();
    let (saved, run, lead, _, _) = world.accept(&mut store, None, "question", false).unwrap();
    let mut history = Conversation::default();
    let work = Work::begin(&mut history, "Look at this.".into(), None, false);
    let hire = Hire { role: Role::Reviewer, prompt: "Look at this.", ..TASK };
    let (helper, own) = store.employ(&lead, &hire, &history, &work).unwrap();
    history.keep();
    let outcome = world.work(store, own, history, work, false, Vec::new(), i64::MAX);
    assert_eq!(outcome.reason, Reason::Answered);
    let mut store = world.open();
    assert_eq!(store.report(&helper).unwrap(), ("It is wrong at n = 4.".into(), true));
    let found = [(1, "It fails for n = 4.".to_owned()), (2, "The second case is missing.".into())];
    // Whoever says it again adds nothing.
    for _ in 0..2 {
        store.object(helper.run.key, &found, State::Open).unwrap();
    }
    let list = store.objections(run.key).unwrap();
    assert_eq!(
        list.iter().map(|one| (&*one.body, one.state)).collect::<Vec<_>>(),
        [("It fails for n = 4.", State::Open), ("The second case is missing.", State::Open)]
    );
    store.answer_objection(&list[0], State::Resolved, "The case n = 4 is excluded now.").unwrap();
    let (history, work) = (Conversation::default(), Work::default());
    let mut times = Vec::new();
    for now in [lead.since + 5, lead.since + 9] {
        let change = store::Change {
            items: &[Item::User("the result".into())],
            mood: history.mood,
            frame: &history.frame,
            work: &work,
            deadline: lead.deadline,
            now,
            active: 0,
            settled: None,
            sends: None,
            ends: None,
            told: &[helper.run.key],
        };
        store.keep(&lead, &change, &[]).unwrap();
        times.push(world.look().query_row("SELECT told FROM helper", [], |row| row.get::<_, i64>(0)).unwrap());
    }
    assert_eq!(times, [lead.since + 5; 2]);
    drop(store);
    let mut store = world.open();
    recover(&mut store, &saved).unwrap();
    assert!(store.helpers(run.key).unwrap()[0].is_told);
    let states: Vec<_> = store.objections(run.key).unwrap().into_iter().map(|one| one.state).collect();
    assert_eq!(states, [State::Resolved, State::Open]);
}
