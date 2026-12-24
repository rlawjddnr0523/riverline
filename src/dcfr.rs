//! DCFR(Discounted CFR) 반복.

use rayon::prelude::*;

use crate::board::Board;
use crate::spot::Player;
use crate::tree::{Decision, Layout, Node};
use crate::values::{add, add_product, product, reach_after_deal, scratch, sum_in_parallel};

const ALPHA: f64 = 1.5;
const BETA: f64 = 0.0;
const GAMMA: f64 = 2.0;

/// 새 값을 더하기 전에 이전 누적값에 곱하는 할인 계수.
#[derive(Clone, Copy)]
pub(crate) struct Discount {
    positive_regret: f64,
    negative_regret: f64,
    pub(crate) strategy: f64,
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

    /// 누적 regret이 `previous`일 때 곱하는 계수.
    pub(crate) fn regret_factor(self, previous: f64) -> f64 {
        if previous > 0.0 {
            self.positive_regret
        } else {
            self.negative_regret
        }
    }
}

/// 한 번의 순회 동안 바뀌지 않는 값.
#[derive(Clone, Copy)]
pub(crate) struct Pass<'a> {
    pub(crate) layout: &'a Layout,
    /// 누적값을 갱신하는 플레이어.
    pub(crate) hero: Player,
    pub(crate) discount: Discount,
}

/// 노드 아래를 한 번 순회하며 `hero`의 누적값을 갱신하고, `hero`의 콤보별 가치를 `out`에 쓴다.
///
/// 가치는 상대의 도달 확률로만 가중한 counterfactual value다. `out`에 들어 있던 값은 읽지 않고
/// 모든 칸을 덮어쓴다.
pub(crate) fn update(
    node: &mut Node,
    board: &Board,
    pass: Pass,
    hero_reach: &[f64],
    opponent_reach: &[f64],
    out: &mut [f64],
) {
    let Pass {
        layout,
        hero,
        discount,
    } = pass;
    match node {
        Node::Decision(decision) if decision.player == hero => {
            let slots = layout.slots(hero);
            let width = out.len();
            let actions = decision.actions.len();
            let mut strategy = scratch(actions * width);
            decision
                .regrets
                .frequencies(actions, slots, width, &mut strategy);
            let mut action_values = scratch(actions * width);
            let mut reach = scratch(width);
            out.fill(0.0);
            for ((child, frequencies), values) in decision
                .children
                .iter_mut()
                .zip(strategy.chunks_exact(width))
                .zip(action_values.chunks_exact_mut(width))
            {
                product(hero_reach, frequencies, &mut reach);
                update(child, board, pass, &reach, opponent_reach, values);
                add_product(out, frequencies, values);
            }
            accumulate(
                decision,
                &strategy,
                &action_values,
                out,
                hero_reach,
                slots,
                discount,
            );
        }
        Node::Decision(decision) => {
            let width = out.len();
            let actions = decision.actions.len();
            let mut strategy = scratch(actions * width);
            decision.regrets.frequencies(
                actions,
                layout.slots(decision.player),
                width,
                &mut strategy,
            );
            let mut values = scratch(width);
            let mut reach = scratch(width);
            out.fill(0.0);
            for (child, frequencies) in decision
                .children
                .iter_mut()
                .zip(strategy.chunks_exact(width))
            {
                product(opponent_reach, frequencies, &mut reach);
                update(child, board, pass, hero_reach, &reach, &mut values);
                add(out, &values);
            }
        }
        Node::Chance(children) => {
            let mut reach = scratch(out.len());
            reach_after_deal(opponent_reach, board.deals().len(), &mut reach);
            // 카드마다의 서브트리는 서로 겹치지 않아 동시에 갱신할 수 있다.
            sum_in_parallel(
                children.par_iter_mut().zip(board.runouts()),
                |(child, runout), values| {
                    update(child, runout, pass, hero_reach, &reach, values);
                },
                board.deals(),
                out,
            );
        }
        Node::Terminal(terminal) => terminal.values(board, hero, opponent_reach, out),
    }
}

/// 할인한 누적 regret과 평균 전략에 이번 반복의 값을 더한다. `slots`는 `decision`에서
/// 행동하는 플레이어의 저장 콤보의 칸 번호다. `strategy`와 `action_values`는 길이가
/// `node_values`와 같은 배열을 액션 순서로 이어 붙인 것이다.
fn accumulate(
    decision: &mut Decision,
    strategy: &[f64],
    action_values: &[f64],
    node_values: &[f64],
    hero_reach: &[f64],
    slots: &[usize],
    discount: Discount,
) {
    let actions = decision.actions.len();
    let width = node_values.len();
    let regrets = decision.regrets.rows_mut(actions, slots.len());
    for (row, values) in regrets.zip(action_values.chunks_exact(width)) {
        for (regret, &slot) in row.iter_mut().zip(slots) {
            let previous = f64::from(*regret);
            let factor = discount.regret_factor(previous);
            *regret = (previous * factor + values[slot] - node_values[slot]) as f32;
        }
    }
    let sums = decision.strategy_sum.rows_mut(actions, slots.len());
    for (row, frequencies) in sums.zip(strategy.chunks_exact(width)) {
        for (sum, &slot) in row.iter_mut().zip(slots) {
            let added = hero_reach[slot] * frequencies[slot];
            *sum = (f64::from(*sum) * discount.strategy + added) as f32;
        }
    }
}
