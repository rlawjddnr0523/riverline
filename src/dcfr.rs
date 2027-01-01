//! DCFR(Discounted CFR) 반복.

use std::slice::ChunksExact;

use crate::board::{Board, Rows};
use crate::spot::Player;
use crate::tables::{self, Update, frequencies};
use crate::tree::{Decision, Node, Street};
use crate::values::{add, add_product, product, scratch};

const ALPHA: f64 = 1.5;
const BETA: f64 = 0.0;
const GAMMA: f64 = 2.0;

/// 새 값을 더하기 전에 이전 누적값에 곱하는 할인 계수.
#[derive(Clone, Copy)]
pub(crate) struct Discount {
    pub(crate) positive_regret: f64,
    pub(crate) negative_regret: f64,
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
pub(crate) struct Pass {
    /// 누적값을 갱신하는 플레이어.
    pub(crate) hero: Player,
    pub(crate) discount: Discount,
}

/// `street`와 그 뒤 스트리트들을 한 번 순회하며 `pass.hero`의 누적값을 갱신하고, `pass.hero`의
/// 콤보별 가치를 `out`에 쓴다. `tables`는 `board`에서의 누적값이다.
///
/// 가치는 상대의 도달 확률로만 가중한 counterfactual value다. `out`에 들어 있던 값은 읽지 않고
/// 모든 칸을 덮어쓴다. 도달 확률과 `out`은 칸 순서다.
pub(crate) fn update(
    street: &Street,
    board: &Board,
    pass: Pass,
    tables: &mut [f32],
    hero_reach: &[f64],
    opponent_reach: &[f64],
    out: &mut [f64],
) {
    let hero = pass.hero;
    let Update {
        regrets,
        strategy_sums,
        opponent_regrets,
        below,
    } = Update::new(street, board, hero, tables);
    let routes = &street.routes;
    let discount = pass.discount;
    if board.is_river() {
        let width = board.width(hero);
        if width == 0 {
            return out.fill(0.0);
        }
        let ends = routes.river_values(board, hero, opponent_regrets, opponent_reach);
        let reach = board.to_board_order(hero, hero_reach);
        let mut values = scratch(width);
        let mut climb = Climb {
            hero,
            discount,
            regrets,
            strategy_sums,
            ends: ends.chunks_exact(width),
        };
        climb.node_values(&street.root, &reach, &mut values);
        return board.to_slot_order(hero, &values, out);
    }

    let own_reaches = routes.reaches(hero, regrets, hero_reach);
    let own_reaches = Rows {
        values: &own_reaches,
        width: hero_reach.len(),
    };
    let their_reaches = routes.reaches(hero.opponent(), opponent_regrets, opponent_reach);
    let their_reaches = Rows {
        values: &their_reaches,
        width: opponent_reach.len(),
    };
    let ends = routes.values_before_river(
        board,
        hero,
        their_reaches,
        // 카드마다의 누적값은 서로 겹치지 않아 동시에 갱신할 수 있다.
        tables::runouts(street, board, below),
        |end, (street, board, tables), opponent_reach, values| {
            let hero_reach = end.reach(hero, own_reaches);
            update(
                street,
                board,
                pass,
                tables,
                hero_reach,
                opponent_reach,
                values,
            );
        },
    );
    let mut climb = Climb {
        hero,
        discount,
        regrets,
        strategy_sums,
        ends: ends.chunks_exact(out.len()),
    };
    climb.node_values(&street.root, hero_reach, out);
}

/// 한 스트리트의 끝 지점들에서 올라오며 누적값을 갱신한다. 배열은 모두 그 보드의 순서다.
pub(crate) struct Climb<'a> {
    pub(crate) hero: Player,
    pub(crate) discount: Discount,
    pub(crate) regrets: &'a mut [f32],
    pub(crate) strategy_sums: &'a mut [f32],
    /// 끝 지점들의 가치 중 아직 만나지 않은 것.
    pub(crate) ends: ChunksExact<'a, f64>,
}

impl<'a> Climb<'a> {
    /// `node`에서 갱신하는 플레이어의 콤보별 가치를 `out`에 쓴다.
    pub(crate) fn node_values(&mut self, node: &Node, hero_reach: &[f64], out: &mut [f64]) {
        let decision = match node {
            Node::Decision(decision) => decision,
            Node::Chance(_) | Node::Terminal(_) => return out.copy_from_slice(self.next_end()),
        };
        if let [only] = decision.children.as_slice() {
            // 고를 것이 하나뿐이면 빈도가 언제나 1이라 배울 것이 없다.
            self.node_values(only, hero_reach, out);
        } else if decision.player == self.hero {
            self.hero_values(decision, hero_reach, out);
        } else {
            self.sum_children(decision, hero_reach, out);
        }
    }

    /// [`Climb::node_values`]와 같지만, `node`가 끝 지점이면 이미 구해 둔 배열을 `space`에 옮기지
    /// 않고 그대로 돌려준다.
    fn child_values<'v>(
        &mut self,
        node: &Node,
        hero_reach: &[f64],
        space: &'v mut [f64],
    ) -> &'v [f64]
    where
        'a: 'v,
    {
        if let Node::Decision(_) = node {
            self.node_values(node, hero_reach, space);
            space
        } else {
            self.next_end()
        }
    }

    fn next_end(&mut self) -> &'a [f64] {
        self.ends.next().expect("끝 지점마다 가치가 하나씩 있다")
    }

    /// 상대가 행동하는 노드의 가치. 상대의 빈도는 끝 지점의 가치에 이미 들어 있다.
    fn sum_children(&mut self, decision: &Decision, hero_reach: &[f64], out: &mut [f64]) {
        let mut space = scratch(out.len());
        let (first, rest) = decision.children.split_first().expect("행동이 있다");
        self.node_values(first, hero_reach, out);
        for child in rest {
            add(out, self.child_values(child, hero_reach, &mut space));
        }
    }

    /// 갱신하는 플레이어가 행동하는 노드의 가치를 구하고 누적값을 갱신한다.
    fn hero_values(&mut self, decision: &Decision, hero_reach: &[f64], out: &mut [f64]) {
        let discount = self.discount;
        let width = out.len();
        let actions = decision.actions.len();
        let entries = decision.entries(width);
        let mut space = scratch((2 * actions + 2) * width);
        let (strategy, rest) = space.split_at_mut(actions * width);
        // 노드의 가치를 빼기 전의 새 누적 regret. 끝에 한 번만 `f32`로 줄인다.
        let (advanced, rest) = rest.split_at_mut(actions * width);
        let (reach, computed) = rest.split_at_mut(width);
        frequencies(&self.regrets[entries.clone()], actions, strategy);
        for (action, child) in decision.children.iter().enumerate() {
            let row = entries.start + action * width..entries.start + (action + 1) * width;
            let frequencies = &strategy[action * width..][..width];
            product(hero_reach, frequencies, reach);
            let sums = &mut self.strategy_sums[row.clone()];
            for (sum, reach) in sums.iter_mut().zip(&*reach) {
                *sum = (f64::from(*sum) * discount.strategy + reach) as f32;
            }
            let values = self.child_values(child, reach, computed);
            if action == 0 {
                product(frequencies, values, out);
            } else {
                add_product(out, frequencies, values);
            }
            let advanced = &mut advanced[action * width..][..width];
            let regrets = &self.regrets[row];
            for ((advanced, regret), value) in advanced.iter_mut().zip(regrets).zip(values) {
                let previous = f64::from(*regret);
                *advanced = previous * discount.regret_factor(previous) + value;
            }
        }
        for (regrets, advanced) in self.regrets[entries]
            .chunks_exact_mut(width)
            .zip(advanced.chunks_exact(width))
        {
            for ((regret, advanced), node_value) in regrets.iter_mut().zip(advanced).zip(&*out) {
                *regret = (advanced - node_value) as f32;
            }
        }
    }
}
