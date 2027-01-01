//! BB가 앤티를 내는 게임에서 올인과 폴드만 할 때의 답을, 앱의 연습 화면이 읽는 표로 적는다.
//!
//! `cargo run --release --example ante_chart -- <세 명의 승률표 파일> <사람 수> <스택(bb)> <앤티(bb)> <새 파일>`
//!
//! 세 명의 승률표는 `three_way_table` 예제가 만든다. 몇 초면 끝난다.

use std::error::Error;
use std::iter;

use gto_solver::{HandClass, TableGame, TableSolveConfig, ThreeWayEquities};
use serde_json::{Map, json};

/// 어느 자리든 혼자 전략을 바꿔 더 벌 수 있는 양이 이보다 작아질 때까지 푼다(bb).
const TARGET_GAIN_BB: f64 = 0.00002;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [equities, players, stack, ante, to] = &args[..] else {
        return Err("사용법: ante_chart <세 명의 승률표> <사람 수> <스택> <앤티> <새 파일>".into());
    };
    let (players, stack, ante) = (players.parse()?, stack.parse()?, ante.parse()?);
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(equities)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let game = TableGame::all_in_or_fold(players, stack, ante, &equities)?;
    let solution = game.solve(&TableSolveConfig {
        target_gain_bb: TARGET_GAIN_BB,
        max_iterations: 5_000,
        // 드문 상황도 연습 표에 적으므로 건너뛰지 않는다.
        rare: 0.0,
    })?;
    let gains = solution.values.deviation_gains.iter().copied();
    let gain = gains.fold(0.0, f64::max);
    let mut decisions = Map::new();
    for (index, (decision, values)) in
        iter::zip(game.decisions(), &solution.values.decisions).enumerate()
    {
        let share = |reach: &f64| round(reach / values.reach, 7);
        let evs = values.action_evs.iter();
        let evs = evs.map(|row| row.iter().map(|ev| ev.map(|ev| round(ev, 4))).collect());
        let frequencies = solution.strategy.frequencies[index].iter();
        let value = json!({
            "seat": decision.seat.to_string(),
            "reach": values.reach,
            "actions": decision.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "averages": values.average_frequencies.iter().map(|&value| round(value, 5)).collect::<Vec<_>>(),
            "shares": values.class_reach.iter().map(share).collect::<Vec<_>>(),
            "frequencies": frequencies.map(|row| row.map(|value| round(value, 4)).to_vec()).collect::<Vec<_>>(),
            "evs": evs.collect::<Vec<Vec<Option<f64>>>>(),
        });
        decisions.insert(decision.path.clone(), value);
    }
    println!(
        "{players}명 {stack}bb, 앤티 {ante}bb: {}번 반복, {:.1}초, 더 버는 양 최대 {gain:.6}bb, 결정 {}개",
        solution.iterations,
        solution.solve_time.as_secs_f64(),
        decisions.len()
    );
    let chart = json!({
        "players": players,
        "stack": stack,
        "ante": ante,
        "converged": gain <= TARGET_GAIN_BB,
        "gain": gain,
        "hands": HandClass::all().map(|class| class.to_string()).collect::<Vec<_>>(),
        "decisions": decisions,
    });
    std::fs::write(to, chart.to_string())?;
    Ok(())
}

fn round(value: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(digits);
    (value * scale).round() / scale
}
