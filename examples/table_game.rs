//! 여러 명이 앉은 테이블의 프리플랍을 풀어 요약을 출력한다. 플랍 이후는 승률로 어림한다.
//! `cargo run --release --example table_game -- <세 명의 승률표 파일> <사람 수 3~9> <시작 스택(bb)> [allin]`
//!
//! 승률표 파일은 예제 `three_way_table`로 만든다. 끝에 `allin`을 붙이면 올인과 폴드만 허용한다.

use std::iter;

use gto_solver::{
    HandClass, PreflopActions, PreflopStrategy, RivalOverlap, TableEnd, TableGame, TableModel,
    TableSolution, TableSolveConfig, ThreeWayEquities,
};

/// 이보다 드물게 오는 플랍은 풀지 않고 어림할 후보다(`docs/phase3-nine-handed-plan.md`).
const RARE_FLOP: f64 = 0.001;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, players, stack, actions) = match &args[..] {
        [path, players, stack] => (path, players, stack, PreflopActions::default()),
        [path, players, stack, only] if only == "allin" => {
            (path, players, stack, PreflopActions::all_in_or_fold())
        }
        _ => {
            return Err(
                "사용법: table_game <승률표 파일> <사람 수> <시작 스택(bb)> [allin]".into(),
            );
        }
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(path)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let (players, stack) = (players.parse()?, stack.parse()?);
    let table = |model: &TableModel| TableGame::many(players, stack, &actions, model, &equities);
    let game = table(&TableModel::default())?;
    println!(
        "{players}명, {stack}bb: 결정 {}개, 끝나는 곳 {}개",
        game.decisions().len(),
        game.ends().len()
    );
    let config = TableSolveConfig {
        target_gain_bb: if players == 3 { 0.001 } else { 0.005 },
        max_iterations: 1_000,
        rare: if players == 3 { 0.0 } else { 1e-5 },
    };
    // 처음에 아무렇게나 행동하면 온갖 곳에 이르러 느리다. 자리가 많으면 모두 폴드하는 데서 시작한다.
    let solution = if players == 3 {
        game.solve(&config)?
    } else {
        game.solve_from(&always(&game, false), &config)?
    };
    print_summary(&game, &solution);
    print_comparisons(&game, &solution, &config, players, &table)?;
    if players == 3 {
        print_decisions(&game, &solution);
    }
    Ok(())
}

fn print_summary(game: &TableGame, solution: &TableSolution) {
    let values = &solution.values;
    println!(
        "{}번 반복, {:.0}초",
        solution.iterations,
        solution.solve_time.as_secs_f64()
    );
    for (index, seat) in game.seats().iter().enumerate() {
        // 앞사람이 모두 폴드했을 때 처음 하는 결정.
        let path = vec!["fold"; index].join("/");
        let first = game.decisions().iter().position(|d| d.path == path);
        let first = first.map_or(String::new(), |at| {
            iter::zip(
                &game.decisions()[at].actions,
                &values.decisions[at].average_frequencies,
            )
            .map(|(action, frequency)| format!(" {action} {:.1}%", 100.0 * frequency))
            .collect()
        });
        println!(
            "{seat}: 평균 손익 {:+.4}bb, 혼자 바꿔 더 버는 양 {:.5}bb, 아무도 안 들어왔을 때{first}",
            values.average_evs[index], values.deviation_gains[index]
        );
    }
    println!(
        "모든 자리의 손익을 더한 것 {:+.5}bb, 끝나는 곳의 확률을 더한 것 {:.5}",
        values.average_evs.iter().sum::<f64>(),
        values.end_reaches.iter().sum::<f64>()
    );

    let mut flops: Vec<(&TableEnd, f64)> = game
        .ends()
        .iter()
        .zip(values.end_reaches.iter().copied())
        .filter(|(end, _)| end.left.len() > 1 && !end.all_in)
        .collect();
    flops.sort_by(|a, b| b.1.total_cmp(&a.1));
    let print_total = |name: &str, chosen: &dyn Fn(&TableEnd, f64) -> bool| {
        let chosen = flops.iter().filter(|(end, reach)| chosen(end, *reach));
        let (count, total) = chosen.fold((0, 0.0), |(n, sum), (_, reach)| (n + 1, sum + reach));
        println!("{name}: {count}가지, 모두 {:.2}%", 100.0 * total);
    };
    println!("\n플랍을 보는 상황");
    print_total("둘이 보고 1,000판에 한 번 이상", &|end, reach| {
        end.left.len() == 2 && reach >= RARE_FLOP
    });
    print_total("둘이 보고 그보다 드묾", &|end, reach| {
        end.left.len() == 2 && reach < RARE_FLOP
    });
    print_total("셋이 봄", &|end, _| end.left.len() == 3);
    for (end, reach) in flops.iter().take(12) {
        let left = end.left.len();
        println!("{:>8.4}% {} ({left}명)", 100.0 * reach, end.path);
    }
}

/// 다르게 어림하거나 다른 데서 시작해 푼 답과 비교한다.
fn print_comparisons(
    game: &TableGame,
    solution: &TableSolution,
    config: &TableSolveConfig,
    players: usize,
    table: &dyn Fn(&TableModel) -> Result<TableGame, gto_solver::PreflopError>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("\n다르게 푼 전략을 이 게임에서 쓰면 혼자 바꿔 더 버는 양 (자리마다, bb)");
    for (name, overlap, three_way_factor) in [
        ("상대끼리의 겹침을 무시하고", RivalOverlap::Ignored, 0.85),
        (
            "셋이 볼 때의 보정을 0.7로 하고",
            RivalOverlap::Excluded,
            0.7,
        ),
        ("셋이 볼 때의 보정을 빼고", RivalOverlap::Excluded, 1.0),
    ] {
        // 자리가 많으면 오래 걸려 하나만 본다. 상대끼리의 겹침은 넷부터 언제나 무시한다.
        if players > 3 && three_way_factor != 1.0 {
            continue;
        }
        let model = TableModel {
            overlap,
            three_way_factor,
            ..TableModel::default()
        };
        let table = table(&model)?;
        let other = if players == 3 {
            table.solve(config)?
        } else {
            table.solve_from(&always(game, false), config)?
        };
        let gains = game.evaluate(&other.strategy)?.deviation_gains;
        println!("{name}: {gains:.5?}");
    }

    if players > 3 {
        return Ok(());
    }

    // 세 명부터는 답이 하나라는 보장이 없다. 언제나 첫 행동이나 마지막 행동만 하는 데서 시작해 다시 푼다.
    println!("\n다른 데서 시작해 풀면 손익이 달라지는 양 (자리마다, bb)");
    for last in [false, true] {
        let other = game.solve_from(&always(game, last), config)?;
        let moved: Vec<f64> = iter::zip(&other.values.average_evs, &solution.values.average_evs)
            .map(|(other, usual)| other - usual)
            .collect();
        println!(
            "언제나 {} 행동: {moved:+.5?} ({}번 반복)",
            if last { "마지막" } else { "첫" },
            other.iterations
        );
    }
    Ok(())
}

/// 언제나 첫 행동이나 마지막 행동만 하는 전략.
fn always(game: &TableGame, last: bool) -> PreflopStrategy {
    let frequencies = game.decisions().iter().map(|decision| {
        let chosen = if last { decision.actions.len() - 1 } else { 0 };
        let share = |action| if action == chosen { 1.0 } else { 0.0 };
        (0..decision.actions.len())
            .map(|action| [share(action); HandClass::COUNT])
            .collect()
    });
    PreflopStrategy {
        frequencies: frequencies.collect(),
    }
}

fn print_decisions(game: &TableGame, solution: &TableSolution) {
    println!("\n결정마다 (이를 확률, 행동의 평균 빈도)");
    for (decision, values) in game.decisions().iter().zip(&solution.values.decisions) {
        let actions: Vec<String> = iter::zip(&decision.actions, &values.average_frequencies)
            .map(|(action, frequency)| format!("{action} {:.1}%", 100.0 * frequency))
            .collect();
        let path = if decision.path.is_empty() {
            "-"
        } else {
            &decision.path
        };
        println!(
            "{:>8.4}% {path:<40} {}: {}",
            100.0 * values.reach,
            decision.seat,
            actions.join(", ")
        );
    }

    println!("\n첫 결정에서 폴드하지 않는 핸드 클래스의 비율(%)");
    let folds = &solution.strategy.frequencies[0][0];
    for row in HandClass::all().collect::<Vec<_>>().chunks(13) {
        let cells: Vec<String> = row
            .iter()
            .map(|class| format!("{class:<3}{:>4.0}", 100.0 * (1.0 - folds[class.index()])))
            .collect();
        println!("{}", cells.join(" "));
    }
}
