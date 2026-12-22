//! 게임 트리와 노드별 누적값.

use crate::combo::Combo;
use crate::river::RiverBoard;
use crate::spot::Player;
use crate::values::{ComboValues, ZEROS};

/// 결정 노드에서 고를 수 있는 행동.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    Check,
    Bet,
    Fold,
    Call,
}

/// 게임 트리의 한 지점.
pub(crate) enum Node {
    Decision(Decision),
    Terminal(Terminal),
}

/// 종료 노드.
///
/// `stake`는 이긴 쪽이 얻고 진 쪽이 잃는 양이며 시작 팟 대비 비율이다.
/// 시작 팟을 절반씩 낸 것으로 보면 두 플레이어의 가치 합이 항상 0이 된다.
pub(crate) enum Terminal {
    Fold { folder: Player, stake: f64 },
    Showdown { stake: f64 },
}

impl Terminal {
    /// `hero`의 콤보별 가치를 `out`에 쓴다. 상대의 도달 확률로만 가중한 값이다.
    pub(crate) fn values(
        &self,
        river: &RiverBoard,
        hero: Player,
        opponent_reach: &ComboValues,
        out: &mut ComboValues,
    ) {
        let stake = match *self {
            Terminal::Showdown { stake } => {
                river.showdown(opponent_reach, out);
                stake
            }
            Terminal::Fold { folder, stake } => {
                river.compatible_reach(opponent_reach, out);
                if folder == hero { -stake } else { stake }
            }
        };
        for value in out.iter_mut() {
            *value *= stake;
        }
    }
}

pub(crate) struct Decision {
    pub(crate) player: Player,
    pub(crate) actions: Vec<Action>,
    pub(crate) children: Vec<Node>,
    pub(crate) regrets: ActionTable,
    pub(crate) strategy_sum: ActionTable,
}

impl Decision {
    fn node(player: Player, branches: Vec<(Action, Node)>) -> Node {
        let (actions, children): (Vec<_>, Vec<_>) = branches.into_iter().unzip();
        Node::Decision(Decision {
            player,
            regrets: ActionTable::new(actions.len()),
            strategy_sum: ActionTable::new(actions.len()),
            actions,
            children,
        })
    }
}

/// 액션마다 콤보 1,326개의 누적값을 한 행씩 담은 표.
pub(crate) struct ActionTable(Vec<[f32; Combo::COUNT]>);

impl ActionTable {
    fn new(action_count: usize) -> ActionTable {
        ActionTable(vec![[0.0; Combo::COUNT]; action_count])
    }

    pub(crate) fn rows_mut(&mut self) -> impl Iterator<Item = &mut [f32; Combo::COUNT]> {
        self.0.iter_mut()
    }

    /// 콤보마다 양수 값에 비례하는 액션 빈도를 구한다. 양수가 없으면 균등하게 나눈다.
    pub(crate) fn frequencies(&self) -> Vec<ComboValues> {
        let mut sums = ZEROS;
        for row in &self.0 {
            for (sum, &value) in sums.iter_mut().zip(row) {
                *sum += f64::from(value.max(0.0));
            }
        }
        let uniform = 1.0 / self.0.len() as f64;
        self.0
            .iter()
            .map(|row| {
                let mut frequencies = ZEROS;
                for ((frequency, &value), sum) in frequencies.iter_mut().zip(row).zip(sums) {
                    *frequency = if sum > 0.0 {
                        f64::from(value.max(0.0)) / sum
                    } else {
                        uniform
                    };
                }
                frequencies
            })
            .collect()
    }
}

/// 벳 크기 하나, 레이즈 없는 리버 트리. `bet`은 시작 팟 대비 비율이다.
pub(crate) fn river_tree(bet: f64) -> Node {
    let showdown = |stake| Node::Terminal(Terminal::Showdown { stake });
    let facing_bet = |player| {
        let fold = Terminal::Fold {
            folder: player,
            stake: 0.5,
        };
        Decision::node(
            player,
            vec![
                (Action::Fold, Node::Terminal(fold)),
                (Action::Call, showdown(0.5 + bet)),
            ],
        )
    };
    let after_check = Decision::node(
        Player::Ip,
        vec![
            (Action::Check, showdown(0.5)),
            (Action::Bet, facing_bet(Player::Oop)),
        ],
    );
    Decision::node(
        Player::Oop,
        vec![
            (Action::Check, after_check),
            (Action::Bet, facing_bet(Player::Ip)),
        ],
    )
}
