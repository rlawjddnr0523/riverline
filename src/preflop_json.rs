//! `--preflop`의 실행과 JSON 변환.

use std::error::Error;
use std::io::Write;

use gto_solver::{HandClass, PreflopActions, PreflopGame, PreflopSolution, PreflopSolveConfig};
use serde::Serialize;

const OOP_FACTOR: f64 = PreflopGame::DEFAULT_OOP_FACTOR;
const FLOP_VALUES_NOTE: &str = "플랍 이후의 가치는 플랍을 풀지 않고 승률로 어림한 값입니다. \
                                전략과 EV도 어림이며 최종 답이 아닙니다";

/// 시작 스택이 `stack`bb인 2인 프리플랍 게임을 푼다.
pub fn run(stack: &str) -> Result<(), Box<dyn Error>> {
    let starting_stack = stack
        .parse()
        .map_err(|_| format!("시작 스택은 숫자(bb)여야 합니다: '{stack}'"))?;
    let game = PreflopGame::new(starting_stack, &PreflopActions::default())?;
    let flop_values = game.equity_flop_values(OOP_FACTOR)?;
    let solution = game.solve(&flop_values, &PreflopSolveConfig::default())?;
    let mut stderr = std::io::stderr();
    let _ = writeln!(
        stderr,
        "반복 {}: exploitability {:.6}% (시작 팟 대비)",
        solution.iterations,
        solution.values.exploitability * 100.0
    );
    let _ = writeln!(stderr, "주의: {FLOP_VALUES_NOTE}");
    crate::print_json(&PreflopJson::new(&game, &solution))
}

/// EV는 모두 핸드를 시작할 때의 칩을 0으로 둔 손익(bb)이다.
#[derive(Serialize)]
struct PreflopJson {
    /// 두 플레이어의 시작 스택(bb).
    starting_stack: f64,
    flop_values: FlopValuesJson,
    /// 시작 팟(1.5bb) 대비 비율. `flop_values`를 고정한 게임에서의 값이다.
    exploitability: f64,
    iterations: u32,
    total_seconds: f64,
    /// 모든 핸드의 평균 손익.
    sb_average_ev: f64,
    bb_average_ev: f64,
    decisions: Vec<DecisionJson>,
    flops: Vec<FlopJson>,
}

/// 플랍 이후의 가치를 구한 방법.
#[derive(Serialize)]
struct FlopValuesJson {
    method: &'static str,
    oop_factor: f64,
    note: &'static str,
}

#[derive(Serialize)]
struct DecisionJson {
    /// 액션 경로. 첫 결정은 빈 문자열이다.
    path: String,
    player: String,
    /// 핸드 하나에서 이 결정에 이를 확률.
    reach: f64,
    actions: Vec<String>,
    /// `actions`와 같은 순서다. 이 결정에 이르렀을 때의 평균이다.
    average_frequencies: Vec<f64>,
    hand_classes: Vec<HandClassJson>,
}

#[derive(Serialize)]
struct HandClassJson {
    hand_class: String,
    /// 이 클래스를 받고 이 결정에 이를 확률. 모두 더하면 결정의 `reach`다.
    reach: f64,
    /// `actions`와 같은 순서다.
    frequencies: Vec<f64>,
    /// `actions`와 같은 순서다. 상대가 이 결정까지 오는 일이 없으면 `null`이다.
    action_evs: Vec<Option<f64>>,
}

#[derive(Serialize)]
struct FlopJson {
    path: String,
    pot: f64,
    effective_stack: f64,
    /// 핸드 하나에서 이 플랍에 이를 확률.
    reach: f64,
}

impl PreflopJson {
    fn new(game: &PreflopGame, solution: &PreflopSolution) -> PreflopJson {
        let values = &solution.values;
        let decisions = game
            .decisions()
            .iter()
            .zip(&values.decisions)
            .zip(&solution.strategy.frequencies)
            .map(|((decision, values), frequencies)| DecisionJson {
                path: decision.path.clone(),
                player: decision.player.to_string(),
                reach: values.reach,
                actions: decision.actions.iter().map(ToString::to_string).collect(),
                average_frequencies: values.average_frequencies.clone(),
                hand_classes: HandClass::all()
                    .map(|hand_class| {
                        let index = hand_class.index();
                        HandClassJson {
                            hand_class: hand_class.to_string(),
                            reach: values.class_reach[index],
                            frequencies: frequencies.iter().map(|action| action[index]).collect(),
                            action_evs: values.action_evs.iter().map(|evs| evs[index]).collect(),
                        }
                    })
                    .collect(),
            })
            .collect();
        let flops = game
            .flops()
            .iter()
            .zip(&values.flops)
            .map(|(flop, values)| FlopJson {
                path: flop.path.clone(),
                pot: flop.pot,
                effective_stack: flop.effective_stack,
                reach: values.reach,
            })
            .collect();
        PreflopJson {
            starting_stack: game.starting_stack(),
            flop_values: FlopValuesJson {
                method: "equity_approximation",
                oop_factor: OOP_FACTOR,
                note: FLOP_VALUES_NOTE,
            },
            exploitability: values.exploitability,
            iterations: solution.iterations,
            total_seconds: solution.solve_time.as_secs_f64(),
            sb_average_ev: values.sb_average_ev,
            bb_average_ev: values.bb_average_ev,
            decisions,
            flops,
        }
    }
}
