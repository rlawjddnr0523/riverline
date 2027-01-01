//! 시험용: 앤티를 넣은 여러 명의 올인·폴드 게임을 풀어, 공개 표와 견줄 수 있게 자리마다의 답을 적는다.
//! `cargo run --release --example all_in_chart -- <세 명의 승률표 파일> <사람 수> <스택(bb)> <앤티의 합(bb)> <저장할 파일>`

use std::error::Error;
use std::iter;

use gto_solver::{
    HandClass, PreflopActions, TableGame, TableModel, TableSolveConfig, ThreeWayEquities,
};
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [equities, players, stack, dead, out] = &args[..] else {
        return Err(
            "사용법: all_in_chart <승률표 파일> <사람 수> <스택> <앤티의 합> <저장할 파일>".into(),
        );
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(equities)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    let actions = PreflopActions::all_in_or_fold();
    let model = TableModel::default();
    let mut game = TableGame::many(
        players.parse()?,
        stack.parse()?,
        &actions,
        &model,
        &equities,
    )?;
    game.add_dead(dead.parse()?);
    let solution = game.solve(&TableSolveConfig {
        target_gain_bb: 0.0002,
        max_iterations: 2_000,
        rare: 0.0,
    })?;
    let gains = &solution.values.deviation_gains;
    println!(
        "{players}명 {stack}bb 앤티 {dead}bb: 결정 {}개, {}번, 더 버는 양 최대 {:.5}bb",
        game.decisions().len(),
        solution.iterations,
        gains.iter().copied().fold(0.0, f64::max)
    );
    let mut rows = Vec::new();
    for (index, (decision, values)) in
        iter::zip(game.decisions(), &solution.values.decisions).enumerate()
    {
        // 앞사람이 모두 폴드한 자리와, 한 명만 올인하고 나머지는 폴드한 자리만 적는다.
        let taken: Vec<&str> = decision.path.split('/').filter(|a| !a.is_empty()).collect();
        if taken.iter().filter(|&&action| action != "fold").count() > 1 {
            continue;
        }
        let classes: Vec<Value> = HandClass::all()
            .map(|class| {
                let at = class.index();
                let ev = |action: usize| values.action_evs[action][at];
                json!([
                    class.to_string(),
                    solution.strategy.frequencies[index][1][at],
                    ev(1).zip(ev(0)).map(|(a, b)| a - b)
                ])
            })
            .collect();
        rows.push(json!({"path": decision.path, "seat": decision.seat.to_string(), "often": values.average_frequencies[1], "classes": classes}));
    }
    std::fs::write(out, serde_json::to_vec(&rows)?)?;
    Ok(())
}
