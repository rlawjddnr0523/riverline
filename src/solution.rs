//! 스팟 풀이와 결과 조회.

use crate::combo::Combo;
use crate::dcfr::{self, Discount};
use crate::exploitability::exploitability;
use crate::river::RiverBoard;
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::tree::{Action, Node, river_tree};
use crate::values::{ComboValues, ZEROS};

/// exploitability는 순회 두 번만큼 비싸서 매 반복이 아니라 이 간격마다 계산한다.
const CHECK_INTERVAL: u32 = 10;

/// 스팟을 DCFR로 푼다. 목표 exploitability 이하가 되거나 최대 반복 횟수에 닿으면 멈춘다.
pub fn solve(config: &SpotConfig) -> Result<Solution, SpotError> {
    let spot = Spot::new(config)?;
    let river = RiverBoard::new(spot.board);
    let oop = initial_reach(spot.range(Player::Oop));
    let ip = initial_reach(spot.range(Player::Ip));
    let mut root = river_tree(spot.bet);

    let mut values = ZEROS;
    let mut iterations = 0;
    let exploitability = loop {
        iterations += 1;
        let discount = Discount::at(iterations);
        for (hero, own, opponent) in [(Player::Oop, &oop, &ip), (Player::Ip, &ip, &oop)] {
            dcfr::update(
                &mut root,
                &river,
                hero,
                own,
                opponent,
                discount,
                &mut values,
            );
        }

        let is_last = iterations == spot.max_iterations;
        if is_last || iterations % CHECK_INTERVAL == 0 {
            let exploitability = exploitability(&root, &river, &oop, &ip);
            if is_last || exploitability <= spot.target_exploitability {
                break exploitability;
            }
        }
    };

    Ok(Solution {
        root,
        spot,
        exploitability,
        iterations,
    })
}

/// 루트에서의 도달 확률. 레인지에 든 콤보는 그 가중치, 나머지는 0이다.
fn initial_reach(range: &[(Combo, f32)]) -> ComboValues {
    let mut reach = ZEROS;
    for &(combo, weight) in range {
        reach[combo.index()] = f64::from(weight);
    }
    reach
}

/// 풀이 결과. 전략은 모두 평균 전략이다.
pub struct Solution {
    root: Node,
    spot: Spot,
    exploitability: f64,
    iterations: u32,
}

impl Solution {
    /// 최종 exploitability. 시작 팟 대비 비율이다.
    pub fn exploitability(&self) -> f64 {
        self.exploitability
    }

    /// 멈출 때까지 돈 반복 횟수.
    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    /// 루트 노드의 전략. OOP의 첫 결정이다.
    pub fn root(&self) -> NodeStrategy {
        self.node(&[]).expect("루트는 항상 결정 노드다")
    }

    /// 루트에서 `path`의 행동을 차례로 따라간 결정 노드의 전략.
    /// 없는 행동이 있거나 도착한 곳이 결정 노드가 아니면 `None`.
    pub fn node(&self, path: &[Action]) -> Option<NodeStrategy> {
        let mut node = &self.root;
        for action in path {
            let Node::Decision(decision) = node else {
                return None;
            };
            let index = decision.actions.iter().position(|a| a == action)?;
            node = &decision.children[index];
        }
        let Node::Decision(decision) = node else {
            return None;
        };

        let frequencies = decision.strategy_sum.frequencies();
        Some(NodeStrategy {
            player: decision.player,
            actions: decision.actions.clone(),
            combos: self
                .spot
                .range(decision.player)
                .iter()
                .map(|&(combo, weight)| ComboStrategy {
                    combo,
                    weight,
                    frequencies: frequencies
                        .iter()
                        .map(|row| row[combo.index()] as f32)
                        .collect(),
                })
                .collect(),
        })
    }
}

/// 결정 노드 하나의 콤보별 액션 빈도.
#[derive(Clone, PartialEq, Debug)]
pub struct NodeStrategy {
    /// 이 노드에서 행동하는 플레이어.
    pub player: Player,
    pub actions: Vec<Action>,
    pub combos: Vec<ComboStrategy>,
}

/// 콤보 하나의 액션 빈도. 합은 1이다.
///
/// 상대 레인지의 모든 콤보와 카드가 겹쳐 실제로 나올 수 없는 콤보는 배울 값이 없어 균등 빈도로 남는다.
#[derive(Clone, PartialEq, Debug)]
pub struct ComboStrategy {
    pub combo: Combo,
    /// 시작 레인지의 가중치. 이 노드까지의 행동 빈도는 곱하지 않은 값이다.
    pub weight: f32,
    /// `NodeStrategy::actions`와 같은 순서다.
    pub frequencies: Vec<f32>,
}

impl NodeStrategy {
    /// 콤보가 레인지에 없거나 이 노드에 없는 액션이면 `None`.
    pub fn frequency(&self, combo: Combo, action: Action) -> Option<f32> {
        let index = self.actions.iter().position(|&a| a == action)?;
        let strategy = self.combos.iter().find(|s| s.combo == combo)?;
        Some(strategy.frequencies[index])
    }
}
