//! 시험용: 여러 명의 프리플랍을 어림해 풀어, 셋이 보는 플랍의 상황과 레인지를 뽑고 보정값이 틀릴 때의 손해를 잰다.
//! `cargo run --release --example three_way_spots -- <세 명의 승률표 파일> <사람 수> <시작 스택(bb)> <몇 가지> <저장할 파일>`
//!
//! 플랍을 푼 결과는 쓰지 않는다. 둘이 보는 플랍도 승률로 어림하므로 전략으로 쓸 답이 아니다.

use std::collections::HashMap;
use std::error::Error;
use std::iter;
use std::time::Instant;

use gto_solver::{
    HandClass, PreflopActions, PreflopStrategy, Seat, TableGame, TableModel, TableSolution,
    TableSolveConfig, ThreeWayEquities,
};
use serde_json::json;

/// 보정값을 곱하는 사람. 맨 나중에 행동하는 사람만 빼거나, 레이즈한 사람만 뺀다.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Model {
    Position(f64),
    Raiser(f64),
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [equities, players, stack, top, out] = &args[..] else {
        return Err("사용법: three_way_spots <승률표 파일> <사람 수> <시작 스택(bb)> <몇 가지> <저장할 파일>".into());
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(equities)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let (players, stack): (usize, f64) = (players.parse()?, stack.parse()?);
    let game = |model: Model| -> Result<TableGame, Box<dyn Error>> {
        let (Model::Position(factor) | Model::Raiser(factor)) = model;
        let table = TableModel {
            three_way_factor: factor,
            ..TableModel::default()
        };
        let actions = PreflopActions::default();
        let mut game = TableGame::many(players, stack, &actions, &table, &equities)?;
        if matches!(model, Model::Raiser(_)) {
            game.favor_raiser();
        }
        Ok(game)
    };
    let config = TableSolveConfig {
        target_gain_bb: 0.005,
        max_iterations: 1_000,
        rare: 1e-5,
    };
    // 지금 쓰는 것으로 푼 전략과, 시험에서 나온 모양으로 푼 전략.
    let truths = [
        Model::Position(0.85),
        Model::Raiser(0.7),
        Model::Raiser(0.6),
        Model::Raiser(0.8),
    ];
    for (number, solved) in [Model::Position(0.85), Model::Raiser(0.7)]
        .into_iter()
        .enumerate()
    {
        let started = Instant::now();
        let here = game(solved)?;
        let solution = here.solve(&config)?;
        println!(
            "{players}명 {stack}bb, {solved:?}(으)로 풂: {}번, {:.0}초, 더 버는 양 최대 {:.4}bb",
            solution.iterations,
            started.elapsed().as_secs_f64(),
            most(&solution.values.deviation_gains)
        );
        report(&here, &solution);
        for truth in truths.into_iter().filter(|&truth| truth != solved) {
            let values = game(truth)?.evaluate(&solution.strategy)?;
            let shown: Vec<String> = iter::zip(here.seats(), &values.deviation_gains)
                .map(|(seat, gain)| format!("{seat} {gain:.4}"))
                .collect();
            println!(
                "  사실은 {truth:?}이면 더 버는 양 최대 {:.4}bb ({})",
                most(&values.deviation_gains),
                shown.join(", ")
            );
        }
        if number == 1 {
            std::fs::write(
                out,
                serde_json::to_vec(&spots(&here, &solution, stack, top.parse()?)?)?,
            )?;
        }
    }
    Ok(())
}

fn most(gains: &[f64]) -> f64 {
    gains.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// 앞사람이 모두 폴드했을 때 자리마다의 첫 행동.
fn report(game: &TableGame, solution: &TableSolution) {
    for (decision, values) in iter::zip(game.decisions(), &solution.values.decisions) {
        if decision
            .path
            .split('/')
            .all(|action| action == "fold" || action.is_empty())
        {
            let parts: Vec<String> = iter::zip(&decision.actions, &values.average_frequencies)
                .map(|(action, often)| format!("{action} {:.1}%", 100.0 * often))
                .collect();
            println!("    {:5} {}", decision.seat.to_string(), parts.join(", "));
        }
    }
}

/// 셋이 플랍을 보는 곳을 잦은 순으로 고른다. `three_way_flop solve`가 읽는 모양이다.
fn spots(
    game: &TableGame,
    solution: &TableSolution,
    stack: f64,
    top: usize,
) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
    let decisions: HashMap<&str, usize> = game
        .decisions()
        .iter()
        .enumerate()
        .map(|(index, decision)| (decision.path.as_str(), index))
        .collect();
    let mut ends: Vec<usize> = (0..game.ends().len())
        .filter(|&at| game.ends()[at].left.len() == 3 && !game.ends()[at].all_in)
        .collect();
    let reaches = &solution.values.end_reaches;
    ends.sort_by(|&a, &b| reaches[b].total_cmp(&reaches[a]));
    println!(
        "  셋이 플랍을 보는 곳 {}가지, 합 {:.2}%",
        ends.len(),
        100.0 * ends.iter().map(|&at| reaches[at]).sum::<f64>()
    );
    let order = |seat: &Seat| match seat {
        Seat::Sb => 0,
        Seat::Bb => 1,
        _ => {
            2 + game
                .seats()
                .iter()
                .position(|other| other == seat)
                .unwrap_or(0)
        }
    };
    let mut found = Vec::new();
    for &at in ends.iter().take(top) {
        let end = &game.ends()[at];
        let (ranges, raiser) = ranges(game, &solution.strategy, &decisions, &end.path)?;
        let mut left = end.left.clone();
        left.sort_by_key(order);
        let highest = end.put.iter().copied().fold(0.0, f64::max);
        let before = raiser.and_then(|raiser| left.iter().position(|&seat| seat == raiser));
        let seats: Vec<String> = left.iter().map(ToString::to_string).collect();
        let mine: Vec<&Vec<f64>> = left.iter().map(|seat| &ranges[&seat.to_string()]).collect();
        let wide: Vec<String> = mine
            .iter()
            .map(|range| {
                let sum: f64 = HandClass::all()
                    .map(|class| class.combo_count() as f64 * range[class.index()])
                    .sum();
                format!("{:.1}%", sum / 13.26)
            })
            .collect();
        println!(
            "  {:.3}% 팟 {:.1} 남은 칩 {:.1} {} 레인지 {} 올린 자리 {before:?} {}",
            100.0 * reaches[at],
            end.put.iter().sum::<f64>(),
            stack - highest,
            seats.join(","),
            wide.join(","),
            end.path
        );
        found.push(
            json!({"path": end.path, "pot": end.put.iter().sum::<f64>(), "stack": stack - highest,
            "before": before, "reach": reaches[at], "seats": seats, "ranges": mine}),
        );
    }
    Ok(found)
}

/// 자리의 이름마다.
type Ranges = HashMap<String, Vec<f64>>;

/// `path`에 이를 때 자리마다의 레인지와 마지막으로 올린 자리.
fn ranges(
    game: &TableGame,
    strategy: &PreflopStrategy,
    decisions: &HashMap<&str, usize>,
    path: &str,
) -> Result<(Ranges, Option<Seat>), Box<dyn Error>> {
    let mut ranges: Ranges = game
        .seats()
        .iter()
        .map(|seat| (seat.to_string(), vec![1.0; HandClass::COUNT]))
        .collect();
    let (mut before, mut raiser) = (String::new(), None);
    for taken in path.split('/') {
        // 폴드밖에 없는 곳은 결정으로 세지 않는다.
        if let Some(&index) = decisions.get(before.as_str()) {
            let decision = &game.decisions()[index];
            let action = decision
                .actions
                .iter()
                .position(|action| action.to_string() == taken)
                .ok_or("행동이 없다")?;
            let range = ranges
                .get_mut(&decision.seat.to_string())
                .ok_or("자리가 없다")?;
            for (weight, often) in iter::zip(range, strategy.frequencies[index][action]) {
                *weight *= often;
            }
            if taken.starts_with("raise") {
                raiser = Some(decision.seat);
            }
        }
        if !before.is_empty() {
            before.push('/');
        }
        before.push_str(taken);
    }
    Ok((ranges, raiser))
}
