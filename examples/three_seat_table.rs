//! 세 명이 앉은 테이블의 프리플랍을 풀어 요약을 출력한다. 플랍 이후는 승률로 어림한다.
//! `cargo run --release --example three_seat_table -- <세 명의 승률표 파일> <시작 스택(bb)> [allin]`
//!
//! 승률표 파일은 예제 `three_way_table`로 만든다. 끝에 `allin`을 붙이면 올인과 폴드만 허용한다.

use std::iter;

use gto_solver::{
    HandClass, PreflopActions, PreflopStrategy, RivalOverlap, TableGame, TableSolveConfig,
    ThreeSeatModel, ThreeWayEquities,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, stack, actions) = match &args[..] {
        [path, stack] => (path, stack, PreflopActions::default()),
        [path, stack, only] if only == "allin" => (path, stack, PreflopActions::all_in_or_fold()),
        _ => return Err("사용법: three_seat_table <승률표 파일> <시작 스택(bb)> [allin]".into()),
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(path)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let stack = stack.parse()?;
    let table = |model: &ThreeSeatModel| TableGame::three(stack, &actions, model, &equities);
    let game = table(&ThreeSeatModel::default())?;
    let config = TableSolveConfig::default();
    let solution = game.solve(&config)?;
    let values = &solution.values;

    println!(
        "{}번 반복, {:.0}초",
        solution.iterations,
        solution.solve_time.as_secs_f64()
    );
    for (index, seat) in game.seats().iter().enumerate() {
        println!(
            "{seat}: 평균 손익 {:+.4}bb, 혼자 바꿔 더 버는 양 {:.5}bb",
            values.average_evs[index], values.deviation_gains[index]
        );
    }
    println!(
        "세 자리의 손익을 더한 것 {:+.5}bb, 끝나는 곳의 확률을 더한 것 {:.5}",
        values.average_evs.iter().sum::<f64>(),
        values.end_reaches.iter().sum::<f64>()
    );

    // 다르게 어림해 푼 전략을 이 게임에서 쓰면 얼마나 잃는지 본다. 자리가 더 많아지면 상대끼리의 겹침까지 빼기
    // 어렵고, 셋이 플랍을 볼 때의 보정값은 아직 정하지 않았다.
    for (name, overlap, three_way_factor) in [
        ("상대끼리의 겹침을 무시하고", RivalOverlap::Ignored, 0.85),
        (
            "셋이 볼 때의 보정을 0.7로 하고",
            RivalOverlap::Excluded,
            0.7,
        ),
        ("셋이 볼 때의 보정을 빼고", RivalOverlap::Excluded, 1.0),
    ] {
        let model = ThreeSeatModel {
            overlap,
            three_way_factor,
            ..ThreeSeatModel::default()
        };
        let other = table(&model)?.solve(&config)?;
        let gains = game.evaluate(&other.strategy)?.deviation_gains;
        println!("{name} 푼 전략에서 혼자 바꿔 더 버는 양 {gains:.5?}bb");
    }

    // 세 명부터는 답이 하나라는 보장이 없다. 언제나 첫 행동이나 마지막 행동만 하는 데서 시작해 다시 푼다.
    for last in [false, true] {
        let frequencies = game.decisions().iter().map(|decision| {
            let chosen = if last { decision.actions.len() - 1 } else { 0 };
            let share = |action| if action == chosen { 1.0 } else { 0.0 };
            (0..decision.actions.len())
                .map(|action| [share(action); HandClass::COUNT])
                .collect()
        });
        let start = PreflopStrategy {
            frequencies: frequencies.collect(),
        };
        let other = game.solve_from(&start, &config)?;
        let moved: Vec<f64> = iter::zip(&other.values.average_evs, &values.average_evs)
            .map(|(other, usual)| other - usual)
            .collect();
        println!(
            "{} 행동만 하는 데서 시작하면 {}번 만에 멈추고, 손익은 {moved:+.5?}bb만큼 다르다",
            if last { "마지막" } else { "첫" },
            other.iterations
        );
    }

    println!("\n결정마다 (이를 확률, 행동의 평균 빈도)");
    for (decision, values) in game.decisions().iter().zip(&values.decisions) {
        let actions: Vec<String> = decision
            .actions
            .iter()
            .zip(&values.average_frequencies)
            .map(|(action, frequency)| format!("{action} {:.1}%", 100.0 * frequency))
            .collect();
        println!(
            "{:>8.4}% {:<40} {}: {}",
            100.0 * values.reach,
            if decision.path.is_empty() {
                "-"
            } else {
                &decision.path
            },
            decision.seat,
            actions.join(", ")
        );
    }

    println!("\n플랍을 보는 곳 (이를 확률이 큰 순서)");
    let mut flops: Vec<_> = game
        .ends()
        .iter()
        .zip(&values.end_reaches)
        .filter(|(end, _)| end.left.len() > 1 && !end.all_in)
        .collect();
    flops.sort_by(|a, b| b.1.total_cmp(a.1));
    for (end, reach) in flops {
        println!(
            "{:>8.4}% {} ({}명)",
            100.0 * reach,
            end.path,
            end.left.len()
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
    Ok(())
}
