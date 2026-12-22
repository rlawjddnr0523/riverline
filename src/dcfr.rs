//! DCFR(Discounted CFR) 반복.

use crate::board::Board;
use crate::spot::Player;
use crate::tree::{Decision, Node};
use crate::values::{ComboValues, ZEROS, add, product, reach_after_deal};

const ALPHA: f64 = 1.5;
const BETA: f64 = 0.0;
const GAMMA: f64 = 2.0;

/// 새 값을 더하기 전에 이전 누적값에 곱하는 할인 계수.
#[derive(Clone, Copy)]
pub(crate) struct Discount {
    positive_regret: f64,
    negative_regret: f64,
    strategy: f64,
}

impl Discount {
    /// `iteration`은 1부터 센다. 직전 반복이 끝날 때의 할인을 이번 반복에서 미룬 것과 같다.
    pub(crate) fn at(iteration: u32) -> Discount {
        let previous = f64::from(iteration - 1);
        let ratio = |exponent: f64| {
            let power = previous.powf(exponent);
            power / (power + 1.0)
        };
        Discount {
            positive_regret: ratio(ALPHA),
            negative_regret: ratio(BETA),
            strategy: (previous / (previous + 1.0)).powf(GAMMA),
        }
    }
}

/// 노드 아래를 한 번 순회하며 `hero`의 누적값을 갱신하고, `hero`의 콤보별 가치를 `out`에 쓴다.
///
/// 가치는 상대의 도달 확률로만 가중한 counterfactual value다.
pub(crate) fn update(
    node: &mut Node,
    board: &Board,
    hero: Player,
    hero_reach: &ComboValues,
    opponent_reach: &ComboValues,
    discount: Discount,
    out: &mut ComboValues,
) {
    match node {
        Node::Decision(decision) if decision.player == hero => {
            let strategy = decision.regrets.frequencies();
            let mut action_values = vec![ZEROS; strategy.len()];
            out.fill(0.0);
            for ((child, frequencies), values) in decision
                .children
                .iter_mut()
                .zip(&strategy)
                .zip(&mut action_values)
            {
                let reach = product(hero_reach, frequencies);
                update(child, board, hero, &reach, opponent_reach, discount, values);
                for ((out, frequency), value) in out.iter_mut().zip(frequencies).zip(values) {
                    *out += frequency * *value;
                }
            }
            accumulate(
                decision,
                &strategy,
                &action_values,
                out,
                hero_reach,
                discount,
            );
        }
        Node::Decision(decision) => {
            let strategy = decision.regrets.frequencies();
            let mut values = ZEROS;
            out.fill(0.0);
            for (child, frequencies) in decision.children.iter_mut().zip(&strategy) {
                let reach = product(opponent_reach, frequencies);
                update(
                    child,
                    board,
                    hero,
                    hero_reach,
                    &reach,
                    discount,
                    &mut values,
                );
                add(out, &values);
            }
        }
        Node::Chance(children) => {
            let reach = reach_after_deal(opponent_reach, children.len());
            let mut values = ZEROS;
            out.fill(0.0);
            for (child, runout) in children.iter_mut().zip(board.runouts()) {
                update(
                    child,
                    runout,
                    hero,
                    hero_reach,
                    &reach,
                    discount,
                    &mut values,
                );
                add(out, &values);
            }
        }
        Node::Terminal(terminal) => terminal.values(board, hero, opponent_reach, out),
    }
}

/// 할인한 누적 regret과 평균 전략에 이번 반복의 값을 더한다.
fn accumulate(
    decision: &mut Decision,
    strategy: &[ComboValues],
    action_values: &[ComboValues],
    node_values: &ComboValues,
    hero_reach: &ComboValues,
    discount: Discount,
) {
    for (row, values) in decision.regrets.rows_mut().zip(action_values) {
        for ((regret, value), node_value) in row.iter_mut().zip(values).zip(node_values) {
            let previous = f64::from(*regret);
            let factor = if previous > 0.0 {
                discount.positive_regret
            } else {
                discount.negative_regret
            };
            *regret = (previous * factor + value - node_value) as f32;
        }
    }
    for (row, frequencies) in decision.strategy_sum.rows_mut().zip(strategy) {
        for ((sum, frequency), reach) in row.iter_mut().zip(frequencies).zip(hero_reach) {
            *sum = (f64::from(*sum) * discount.strategy + reach * frequency) as f32;
        }
    }
}
