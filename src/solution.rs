//! 스팟 풀이와 결과 조회.

use std::fmt;

use crate::board::{Board, unseen};
use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::dcfr::{self, Discount};
use crate::exploitability::exploitability;
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::tree::{Action, Decision, Node, game_tree};
use crate::values::{ComboValues, ZEROS};

/// exploitability는 순회 두 번만큼 비싸서 매 반복이 아니라 이 간격마다 계산한다.
const CHECK_INTERVAL: u32 = 10;

/// 스팟을 DCFR로 푼다. 목표 exploitability 이하가 되거나 최대 반복 횟수에 닿으면 멈춘다.
pub fn solve(config: &SpotConfig) -> Result<Solution, SpotError> {
    solve_with_progress(config, |_, _| {})
}

/// [`solve`]와 같고, exploitability를 계산할 때마다 `progress`에 반복 횟수와 그 값을 알린다.
/// 마지막 호출의 값이 결과의 값이다.
pub fn solve_with_progress(
    config: &SpotConfig,
    mut progress: impl FnMut(u32, f64),
) -> Result<Solution, SpotError> {
    let spot = Spot::new(config)?;
    let board = Board::new(spot.board);
    let oop = initial_reach(spot.range(Player::Oop));
    let ip = initial_reach(spot.range(Player::Ip));
    let mut root = game_tree(
        &spot.bet_tree,
        spot.stack,
        spot.board,
        spot.previous_aggressor,
    );

    let mut values = ZEROS;
    let mut iterations = 0;
    let exploitability = loop {
        iterations += 1;
        let discount = Discount::at(iterations);
        for (hero, own, opponent) in [(Player::Oop, &oop, &ip), (Player::Ip, &ip, &oop)] {
            dcfr::update(
                &mut root,
                &board,
                hero,
                own,
                opponent,
                discount,
                &mut values,
            );
        }

        let is_last = iterations == spot.max_iterations;
        if is_last || iterations % CHECK_INTERVAL == 0 {
            let exploitability = exploitability(&root, &board, &oop, &ip);
            progress(iterations, exploitability);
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

/// 액션 경로로 노드를 찾지 못한 오류. `step`은 1부터 센 단계 번호다.
#[derive(Clone, PartialEq, Debug)]
pub enum PathError {
    /// `step`번째 단계가 그 지점에 없는 행동이다. 핸드가 이미 끝났으면 `available`은 비어 있다.
    UnknownAction {
        step: usize,
        found: String,
        available: Vec<Action>,
    },
    /// `step`번째 단계는 `river:<카드>`여야 하는데 아니거나, 이미 보드에 있는 카드다.
    ExpectedCard { step: usize, found: String },
    /// 경로는 맞지만 `step`번째 단계 다음이 카드가 깔리는 지점이라 결정이 없다.
    AwaitingCard { step: usize },
    /// 경로는 맞지만 `step`번째 행동으로 핸드가 끝나 결정이 없다.
    HandOver { step: usize },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::UnknownAction {
                step,
                found,
                available,
            } => {
                write!(f, "액션 경로의 {step}번째 단계 '{found}'은(는) ")?;
                if available.is_empty() {
                    return f
                        .write_str("갈 수 없습니다. 그 앞에서 핸드가 끝나 가능한 액션이 없습니다");
                }
                let available: Vec<String> = available.iter().map(Action::to_string).collect();
                write!(f, "없는 행동입니다. 가능한 액션: {}", available.join(", "))
            }
            PathError::ExpectedCard { step, found } => write!(
                f,
                "액션 경로의 {step}번째 단계 '{found}' 자리에는 보드에 없는 카드를 \
                 river:<카드> 형식으로 적어야 합니다"
            ),
            PathError::AwaitingCard { step } => write!(
                f,
                "액션 경로의 {step}번째 단계 다음은 리버 카드가 깔리는 지점입니다. \
                 river:<카드>를 이어서 적어 주세요"
            ),
            PathError::HandOver { step } => write!(
                f,
                "액션 경로의 {step}번째 단계에서 핸드가 끝나 결정 노드가 없습니다"
            ),
        }
    }
}

impl std::error::Error for PathError {}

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
    /// 카드가 깔린 뒤의 노드는 [`Solution::node_at`]으로만 조회한다.
    pub fn node(&self, path: &[Action]) -> Option<NodeStrategy> {
        let mut node = &self.root;
        for &action in path {
            node = node.child(|a| a == action)?;
        }
        match node {
            Node::Decision(decision) => Some(self.strategy(decision, self.spot.board)),
            Node::Chance(_) | Node::Terminal(_) => None,
        }
    }

    /// `check/bet75/call/river:Kh`처럼 `/`로 구분한 액션 경로의 결정 노드 전략. 빈 문자열은
    /// 루트다. 행동의 표기는 [`Action`]을 문자열로 쓴 것이고, 리버 카드가 깔리는 지점에서는
    /// `river:<카드>`를 쓴다.
    pub fn node_at(&self, path: &str) -> Result<NodeStrategy, PathError> {
        let steps = path.split('/').filter(|_| !path.is_empty());
        let mut node = &self.root;
        let mut board = self.spot.board;
        let mut step = 0;
        for found in steps {
            step += 1;
            node = match node {
                Node::Chance(children) => {
                    let (card, child) = found
                        .strip_prefix("river:")
                        .and_then(|card| card.parse::<Card>().ok())
                        .and_then(|card| {
                            let index = unseen(board).position(|c| c == card)?;
                            Some((card, &children[index]))
                        })
                        .ok_or_else(|| PathError::ExpectedCard {
                            step,
                            found: found.to_string(),
                        })?;
                    board.insert(card);
                    child
                }
                _ => node.child(|a| a.to_string() == found).ok_or_else(|| {
                    PathError::UnknownAction {
                        step,
                        found: found.to_string(),
                        available: node.actions().to_vec(),
                    }
                })?,
            };
        }
        match node {
            Node::Decision(decision) => Ok(self.strategy(decision, board)),
            Node::Chance(_) => Err(PathError::AwaitingCard { step }),
            Node::Terminal(_) => Err(PathError::HandOver { step }),
        }
    }

    /// `board`는 이 노드까지 깔린 카드다. 겹치는 콤보는 결과에서 뺀다.
    fn strategy(&self, decision: &Decision, board: CardSet) -> NodeStrategy {
        let frequencies = decision.strategy_sum.frequencies();
        NodeStrategy {
            player: decision.player,
            actions: decision.actions.clone(),
            combos: self
                .spot
                .range(decision.player)
                .iter()
                .filter(|(combo, _)| !combo.overlaps(board))
                .map(|&(combo, weight)| ComboStrategy {
                    combo,
                    weight,
                    frequencies: frequencies
                        .iter()
                        .map(|row| row[combo.index()] as f32)
                        .collect(),
                })
                .collect(),
        }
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
