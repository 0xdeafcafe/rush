//! What a new step in a long conversation costs: the files it changed and
//! the steps that ran an agent, worked out by the worker that reads it,
//! then what's left for the thread that draws. On a real transcript,
//! read-only.
//!
//! `RUSH_BENCH_TRANSCRIPT=<file> cargo bench -p rush-ui-session-core
//! --bench real`

use std::time::Instant;

use rush_convo::{Item, Session, Tail};

fn ms(f: impl FnOnce()) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let Some(path) = std::env::var_os("RUSH_BENCH_TRANSCRIPT") else {
        println!("RUSH_BENCH_TRANSCRIPT=<a transcript> says what to measure");
        return;
    };
    let kids = rush_ui_base::changes::Kids::new();
    let (s, worker) = std::thread::spawn(move || {
        let mut s = Session::new();
        Tail::new(&path, rush_convo::decode(rush_claude::messages))
            .read(&mut s)
            .unwrap();
        let took = ms(|| {
            std::hint::black_box(rush_ui_base::changes::changes(&s));
        });
        (s, took)
    })
    .join()
    .unwrap();
    let reg = rush_ui_settings::common::reg();
    let ids: Vec<_> = s
        .turns
        .iter()
        .flat_map(|t| &t.items)
        .filter_map(|i| match i {
            Item::Step(id) => Some(*id),
            _ => None,
        })
        .collect();
    let changes = || {
        ms(|| {
            std::hint::black_box(rush_ui_base::changes::changes_with(&s, &kids));
        })
    };
    let spawns = || {
        ms(|| {
            let n = ids
                .iter()
                .filter(|id| {
                    rush_ui_base::spawns::step_spawn(reg, s.step(**id), "claude").is_some()
                })
                .count();
            std::hint::black_box(n);
        })
    };
    println!(
        "{} turns, {} steps · worker: changes {worker:.1} ms, agents run {:.1} · drawing: changes {:.1} at first, {:.1} again",
        s.turns.len(),
        ids.len(),
        spawns(),
        changes(),
        changes(),
    );
}
