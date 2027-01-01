//! 여러 명이 앉은 테이블을 대표 플랍을 풀어 가며 되풀이해 푼다.
//! `cargo run --release --example table_iteration -- <세 명의 승률표 파일> <사람 수> <시작 스택(bb)> <저장 폴더> [옵션]`
//!
//! - `--start allin`: 거의 언제나 올인하는 전략에서 시작한다. 출발점이 달라도 답이 같은지 볼 때 쓴다.
//!   생략하면 거의 언제나 폴드하는 데서 시작한다.
//! - `--favor-raiser <수>`: 셋이 플랍을 볼 때, 맨 나중에 행동하는 사람이 아니라 마지막으로 레이즈한 사람의
//!   승률을 그대로 쓰고 나머지 둘의 승률에 이 수를 곱한다.
//! - `--few`: 끝까지 도는지만 보는 짧은 시험. 플랍을 바퀴마다 두 개, 확인에 세 개만 푼다. 답은 쓰지 않는다.
//! - `--gpu`: 플랍의 리버를 그래픽카드에서 계산한다. `--features gpu`로 빌드해야 한다.
//! - `--threads <수>`: 플랍 풀이에 쓸 스레드 수.
//!
//! 진행은 표준 출력에 한 줄에 하나씩 JSON으로 적는다. 결과는 저장 폴더의 `result.json`이다. 멈췄다가 같은
//! 명령으로 다시 부르면 이어서 한다. 출발점이나 셋이 플랍을 볼 때의 어림, `--gpu`를 바꿀 때는 저장 폴더도
//! 바꾼다.

use std::error::Error;
use std::iter;
use std::path::Path;
use std::time::Instant;

use gto_solver::{
    Card, FlopBatch, FlopSolver, IterationEvent, RepresentativeFlop, TableGame,
    TableIterationConfig, TableIterationEvent, TableIterationReport, TableRoundReport, TableStart,
    TableTrialConfig, ThreeWayEquities, ThreeWayFavorite, iterate_table, peak_memory_bytes,
    solve_flop,
};
use serde_json::{Value, json};

/// Windows 기본 할당자로는 풀이가 몇 배 느려진다.
#[cfg(windows)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// 이보다 드물게 오는 결정은 결과에 적지 않는다.
const SHOWN_REACH: f64 = 1e-7;
/// 카드를 나눠 주는 모의 실험의 판. 고르는 데와 재는 데 저마다 쓴다.
const DEALS: u64 = 4_000_000;

const USAGE: &str = "사용법: table_iteration <승률표 파일> <사람 수> <시작 스택(bb)> <저장 폴더> \
                     [--start allin] [--favor-raiser <수>] [--few] [--gpu] [--threads <수>]";

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [equities, players, stack, folder, options @ ..] = &args[..] else {
        return Err(USAGE.into());
    };
    let mut config = TableIterationConfig {
        players: players.parse()?,
        ..TableIterationConfig::default()
    };
    config.common.starting_stack = stack.parse()?;
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--start" if options.next().is_some_and(|start| start == "allin") => {
                config.start = TableStart::AllIn;
            }
            "--favor-raiser" => {
                config.three_way_favorite = ThreeWayFavorite::Raiser;
                config.three_way_factor = options.next().ok_or(USAGE)?.parse()?;
            }
            "--few" => {
                config.common.flops = few(&config.common.flops, 2);
                config.common.check_flops = few(&config.common.check_flops, 3);
            }
            "--gpu" => config.common.flop_solver = FlopSolver::Gpu,
            "--threads" => config.common.threads = options.next().ok_or(USAGE)?.parse()?,
            _ => return Err(USAGE.into()),
        }
    }
    let solve = match config.common.flop_solver {
        FlopSolver::Cpu => solve_flop,
        #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
        FlopSolver::Gpu => gto_solver::solve_flop_on_gpu,
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "gpu")))]
        FlopSolver::Gpu => {
            return Err(
                "--gpu를 쓰려면 Windows나 macOS에서 --features gpu를 붙여 빌드해야 합니다".into(),
            );
        }
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(equities)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let folder = Path::new(folder);
    let game = config.game(&equities)?;

    let mut progress = Progress::new(&config, &game);
    let report = iterate_table(&config, &equities, folder, solve, |event| {
        progress.show(event);
    })?;
    progress.begin(progress.plan.len() - 1, 0);
    let result = result(&config, game, &report)?;
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join("result.json"), result.to_string())?;
    progress.finish(&format!("결과를 {}에 적음", folder.display()));
    println!("{}", json!({ "end": true, "converged": report.converged }));
    Ok(())
}

/// `flops`의 앞에서부터, 앞서 고른 것과 숫자가 하나도 겹치지 않게 `count`개까지 고른다.
///
/// 같은 숫자가 모든 플랍에 있으면 그 숫자의 페어끼리는 카드가 모자라, 가치를 알 수 있는 플랍이 없다.
fn few(flops: &[RepresentativeFlop], count: usize) -> Vec<RepresentativeFlop> {
    let mut chosen: Vec<RepresentativeFlop> = Vec::new();
    for flop in flops {
        let seen = |card: &Card| {
            let mut cards = chosen.iter().flat_map(|flop| flop.cards);
            cards.any(|other| other.rank() == card.rank())
        };
        if chosen.len() < count && !flop.cards.iter().any(seen) {
            chosen.push(*flop);
        }
    }
    let total: f64 = chosen.iter().map(|flop| flop.weight).sum();
    chosen.iter_mut().for_each(|flop| flop.weight /= total);
    chosen
}

/// 진행을 한 줄씩 적는다. 단계는 플랍 없는 풀이, 바퀴들, 확인, 모의 실험이다.
struct Progress {
    plan: Vec<String>,
    paths: Vec<String>,
    rough_rounds: u32,
    step: Option<usize>,
    started: Instant,
}

impl Progress {
    fn new(config: &TableIterationConfig, game: &TableGame) -> Progress {
        let common = &config.common;
        let mut plan = vec!["플랍 없이 먼저 풀기".to_string()];
        plan.extend((1..=common.rough_rounds).map(|round| format!("거친 {round}바퀴")));
        plan.extend((1..=common.max_rounds).map(|round| format!("정밀 {round}바퀴")));
        plan.push(format!("플랍 {}개로 확인", common.check_flops.len()));
        plan.push("카드를 나눠 주는 모의 실험".to_string());
        println!(
            "{}",
            json!({
                "title": format!("{}명 {}bb: 플랍을 풀어 가며 되풀이", config.players, common.starting_stack),
                "plan": plan,
                "chart": "플랍 하나를 푸는 데 걸린 시간(초)",
                "note": "점 하나가 플랍 하나입니다. 메모리가 많이 드는 플랍부터 풉니다.",
            })
        );
        let mut progress = Progress {
            plan,
            paths: game.flops().iter().map(|flop| flop.path.clone()).collect(),
            rough_rounds: common.rough_rounds,
            step: None,
            started: Instant::now(),
        };
        progress.begin(0, 0);
        progress
    }

    fn step_of(&self, batch: FlopBatch) -> usize {
        match batch {
            FlopBatch::Rough(round) => round as usize,
            FlopBatch::Round(round) => (self.rough_rounds + round) as usize,
            FlopBatch::Check => self.plan.len() - 2,
        }
    }

    fn begin(&mut self, step: usize, parts: usize) {
        if self.step != Some(step) {
            println!("{}", json!({ "step": step, "parts": parts }));
            (self.step, self.started) = (Some(step), Instant::now());
        }
    }

    fn finish(&mut self, result: &str) {
        let seconds = self.started.elapsed().as_secs_f64();
        println!(
            "{}",
            json!({ "done": self.step, "seconds": seconds, "result": result })
        );
        self.step = None;
    }

    fn show(&mut self, event: TableIterationEvent) {
        match event {
            TableIterationEvent::Started(solution) => {
                self.finish(&format!("{}걸음", solution.iterations));
            }
            TableIterationEvent::Flop(IterationEvent::FlopDone {
                batch,
                done,
                total,
                path,
                flop,
                loaded,
                seconds,
                ..
            }) => {
                self.begin(self.step_of(batch), total);
                let cards: String = flop.cards.iter().map(ToString::to_string).collect();
                let source = if loaded { " (저장된 것)" } else { "" };
                let text = format!("/ {total} {path} {cards}{source}");
                println!("{}", json!({ "it": done, "value": seconds, "text": text }));
                if batch == FlopBatch::Check && done == total {
                    self.finish(&format!("플랍 {total}개를 풂"));
                }
            }
            TableIterationEvent::Flop(_) => {}
            TableIterationEvent::RoundDone(round) => {
                self.begin(self.step_of(round.batch), 0);
                self.finish(&format!(
                    "평균 EV 변화 {:.4}bb, 더 버는 양 {:.4}bb, 앞 전략은 {:.4}bb, 새로 푼 상황 {}가지, 건너뛴 상황 {}가지",
                    round.ev_change,
                    most(&round.deviation_gains),
                    most(&round.previous_gains),
                    round.solved.len(),
                    round.reused.len()
                ));
                let paths = |flops: &[usize]| -> Vec<&str> {
                    flops
                        .iter()
                        .map(|&flop| self.paths[flop].as_str())
                        .collect()
                };
                println!(
                    "{}",
                    json!({ "solved": paths(&round.solved), "reused": paths(&round.reused) })
                );
            }
        }
    }
}

fn most(gains: &[f64]) -> f64 {
    gains.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

fn round_json(round: &TableRoundReport) -> Value {
    json!({
        "batch": round.batch.to_string(),
        "solved": round.solved,
        "reused": round.reused,
        "missed": round.missed.len(),
        "seconds": round.seconds,
        "ev_change": round.ev_change,
        "previous_gains": round.previous_gains,
        "deviation_gains": round.deviation_gains,
        "average_evs": round.average_evs,
    })
}

/// 결과 파일의 내용. EV와 더 버는 양은 모두 한 판 평균(bb)이고, 자리의 순서는 `seats`다.
fn result(
    config: &TableIterationConfig,
    mut game: TableGame,
    report: &TableIterationReport,
) -> Result<Value, Box<dyn Error>> {
    let solution = &report.solution;
    for (flop, table) in report.flop_values.iter().enumerate() {
        game.set_flop_values(flop, table.as_ref())?;
    }
    // 풀이의 손익은 상대끼리의 카드 겹침을 무시해 부풀어 있으므로, 카드를 나눠 주어 다시 잰다.
    let trial = game.trial(
        &solution.strategy,
        &TableTrialConfig {
            deals: DEALS,
            ..TableTrialConfig::default()
        },
    )?;
    let seat = |seat| game.seats().iter().position(|&other| other == seat);
    let decisions = iter::zip(game.decisions(), &solution.values.decisions)
        .zip(&solution.strategy.frequencies)
        .filter(|((_, values), _)| values.reach >= SHOWN_REACH)
        .map(|((decision, values), frequencies)| {
            json!({
                "path": decision.path,
                "seat": seat(decision.seat),
                "reach": values.reach,
                "actions": decision.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "average_frequencies": values.average_frequencies,
                "frequencies": frequencies.iter().map(|row| row.to_vec()).collect::<Vec<_>>(),
            })
        });
    let flops = iter::zip(game.flops(), &report.flop_reaches).zip(&report.flop_values);
    let flops = flops.map(|((flop, reach), table)| {
        json!({
            "path": flop.path,
            "ip": flop.ip.to_string(),
            "oop": flop.oop.to_string(),
            "pot": flop.pot,
            "reach": reach.reach,
            // 거짓이면 승률로 어림한 곳이다.
            "solved": table.is_some(),
        })
    });
    let three_way: f64 = iter::zip(game.ends(), &solution.values.end_reaches)
        .filter(|(end, _)| end.left.len() == 3 && !end.all_in)
        .map(|(_, reach)| reach)
        .sum();
    Ok(json!({
        "players": config.players,
        "starting_stack": config.common.starting_stack,
        "start": if config.start == TableStart::AllIn { "allin" } else { "fold" },
        "flops_per_round": config.common.flops.len(),
        "three_way_factor": config.three_way_factor,
        "three_way_favorite": match config.three_way_favorite {
            ThreeWayFavorite::LastToAct => "last",
            ThreeWayFavorite::Raiser => "raiser",
        },
        "flop_solver": match config.common.flop_solver {
            FlopSolver::Cpu => "cpu",
            FlopSolver::Gpu => "gpu",
        },
        "seats": game.seats().iter().map(ToString::to_string).collect::<Vec<_>>(),
        "converged": report.converged,
        "rough_rounds": report.rough_rounds.iter().map(round_json).collect::<Vec<_>>(),
        "rounds": report.rounds.iter().map(round_json).collect::<Vec<_>>(),
        "average_evs": solution.values.average_evs,
        "deviation_gains": solution.values.deviation_gains,
        "check": report.check.as_ref().map(|check| json!({
            "flops": config.common.check_flops.len(),
            "solved": check.solved,
            "missed": check.missed.len(),
            "seconds": check.seconds,
            "average_evs": check.values.average_evs,
            "deviation_gains": check.values.deviation_gains,
        })),
        "trial": trial.iter().map(|seat| json!({
            "average_ev": seat.average_ev.mean,
            "average_ev_error": seat.average_ev.error,
            "gain": seat.gain.mean,
            "gain_error": seat.gain.error,
            "chosen_gain": seat.chosen_gain,
        })).collect::<Vec<_>>(),
        "three_way_flop_reach": three_way,
        "peak_memory_bytes": peak_memory_bytes(),
        "flops": flops.collect::<Vec<_>>(),
        "decisions": decisions.collect::<Vec<_>>(),
    }))
}
