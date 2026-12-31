//! 상대끼리의 카드 겹침을 무시하고 푼 전략을, 카드를 실제로 나눠 주는 모의 실험으로 재 본다.
//! `cargo run --release --example table_trial -- <세 명의 승률표 파일> <사람 수 3~9> <시작 스택(bb)> <표본(만 판)> [씨앗]`
//!
//! 고르는 표본과 재는 표본을 저마다 그만큼 나눠 준다. 플랍 이후는 풀이와 똑같이 승률로 어림한다.

use std::iter;
use std::time::Instant;

use gto_solver::{
    HandClass, PreflopActions, PreflopStrategy, RivalOverlap, SeatTrial, TableGame, TableModel,
    TableSolveConfig, TableTrialConfig, TableValues, ThreeWayEquities,
};

/// 합격 기준(bb). `docs/phase3-nine-handed-plan.md`의 3번이다.
const LIMIT: f64 = 0.02;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, players, stack, samples, seed) = match &args[..] {
        [path, players, stack, samples] => (path, players, stack, samples, 1),
        [path, players, stack, samples, seed] => (path, players, stack, samples, seed.parse()?),
        _ => {
            return Err(
                "사용법: table_trial <승률표 파일> <사람 수> <시작 스택(bb)> <표본(만 판)> [씨앗]"
                    .into(),
            );
        }
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(path)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let players: usize = players.parse()?;
    let stack: f64 = stack.parse()?;
    let trial = TableTrialConfig {
        deals: samples.parse::<u64>()? * 10_000,
        seed,
        ..TableTrialConfig::default()
    };
    let actions = PreflopActions::default();
    let table = |overlap| {
        let model = TableModel {
            overlap,
            ..TableModel::default()
        };
        TableGame::many(players, stack, &actions, &model, &equities)
    };
    let config = TableSolveConfig {
        target_gain_bb: if players == 3 { 0.001 } else { 0.005 },
        max_iterations: 1_000,
        rare: if players == 3 { 0.0 } else { 1e-5 },
    };
    // 넷부터는 언제나 겹침을 무시한다. 셋이면 이 게임의 값이 정확해서 모의 실험을 검증할 수 있다.
    let game = table(RivalOverlap::Excluded)?;
    println!(
        "{players}명, {stack}bb, 표본 {}판씩 둘, 씨앗 {seed}",
        trial.deals
    );
    if players == 3 {
        let solution = game.solve(&config)?;
        println!("\n겹침까지 정확히 빼고 푼 전략 (풀이가 말한 값은 정확하다)");
        report(&game, &solution.strategy, &solution.values, &trial)?;

        let rough = table(RivalOverlap::Ignored)?.solve(&config)?;
        println!("\n겹침을 무시하고 푼 전략 (풀이가 말한 값은 정확한 게임에서 다시 잰 것이다)");
        report(
            &game,
            &rough.strategy,
            &game.evaluate(&rough.strategy)?,
            &trial,
        )?;
    } else {
        let solution = game.solve_from(&always_fold(&game), &config)?;
        println!(
            "{}번 반복, {:.0}초",
            solution.iterations,
            solution.solve_time.as_secs_f64()
        );
        report(&game, &solution.strategy, &solution.values, &trial)?;
    }
    Ok(())
}

fn report(
    game: &TableGame,
    strategy: &PreflopStrategy,
    solved: &TableValues,
    config: &TableTrialConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let seats = game.trial(strategy, config)?;
    println!("모의 실험 {:.0}초", started.elapsed().as_secs_f64());
    println!(
        "자리 | 풀이의 손익 | 진짜 손익 ± 표준 오차 | 차이 | 더 버는 양: 풀이 | 재는 표본 ± 표준 오차 | 고른 표본"
    );
    for (index, (name, seat)) in iter::zip(game.seats(), &seats).enumerate() {
        let SeatTrial {
            average_ev, gain, ..
        } = seat;
        println!(
            "{name:<4} | {:+.5} | {:+.5} ± {:.5} | {:+.5} | {:.5} | {:.5} ± {:.5} | {:.5}",
            solved.average_evs[index],
            average_ev.mean,
            average_ev.error,
            average_ev.mean - solved.average_evs[index],
            solved.deviation_gains[index],
            gain.mean,
            gain.error,
            seat.chosen_gain,
        );
    }
    println!(
        "손익의 합: 풀이 {:+.4}, 진짜 {:+.4}",
        solved.average_evs.iter().sum::<f64>(),
        seats.iter().map(|seat| seat.average_ev.mean).sum::<f64>()
    );
    let worst = |value: &dyn Fn(&SeatTrial) -> f64| seats.iter().map(value).fold(0.0, f64::max);
    println!(
        "가장 큰 값: 재는 표본 {:.5}, 고른 표본 {:.5} (기준 {LIMIT})",
        worst(&|seat| seat.gain.mean),
        worst(&|seat| seat.chosen_gain)
    );
    for (name, seat) in iter::zip(game.seats(), &seats) {
        print_leaks(game, &name.to_string(), seat);
    }
    Ok(())
}

/// 가장 많이 새는 결정 셋과, 거기서 많이 새는 핸드 클래스.
fn print_leaks(game: &TableGame, name: &str, seat: &SeatTrial) {
    let mut totals = vec![0.0; game.decisions().len()];
    for leak in &seat.leaks {
        totals[leak.decision] += leak.gain;
    }
    let mut order: Vec<usize> = (0..totals.len()).collect();
    order.sort_by(|&a, &b| totals[b].total_cmp(&totals[a]));
    println!("\n{name}가 많이 새는 곳");
    for &at in order.iter().take(3) {
        let decision = &game.decisions()[at];
        let classes: Vec<String> = seat
            .leaks
            .iter()
            .filter(|leak| leak.decision == at)
            .take(6)
            .map(|leak| {
                let action = decision.actions[leak.action];
                format!("{}→{action} {:.5}", leak.class, leak.gain)
            })
            .collect();
        let path = if decision.path.is_empty() {
            "-"
        } else {
            &decision.path
        };
        println!("  {:.5} {path}: {}", totals[at], classes.join(", "));
    }
}

/// 언제나 첫 행동(폴드, 할 수 없으면 체크)만 하는 전략.
fn always_fold(game: &TableGame) -> PreflopStrategy {
    let frequencies = game.decisions().iter().map(|decision| {
        (0..decision.actions.len())
            .map(|action| [if action == 0 { 1.0 } else { 0.0 }; HandClass::COUNT])
            .collect()
    });
    PreflopStrategy {
        frequencies: frequencies.collect(),
    }
}
