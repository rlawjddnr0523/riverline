//! 게임 트리와 노드별 누적값.

use std::fmt;

use crate::board::{Board, unseen};
use crate::card::CardSet;
use crate::combo::Combo;
use crate::spot::Player;
use crate::values::{ComboValues, ZEROS};

/// 벳 크기 하나.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BetSize {
    /// 팟 대비 비율. 1.0이 팟 크기다.
    Pot(f64),
    AllIn,
}

/// 스팟에서 허용하는 벳·레이즈 크기와 횟수.
#[derive(Clone, PartialEq, Debug)]
pub struct BetTree {
    pub flop: Vec<BetSize>,
    pub turn: Vec<BetSize>,
    pub river: Vec<BetSize>,
    /// 레이즈 크기. 상대 벳(레이즈)의 몇 배로 올릴지이며 2 이상이다.
    /// 2 이상이면 어느 레이즈든 최소 레이즈 규칙을 지킨다(재레이즈는 더 작아도 될 수 있지만 막는다).
    pub raise_sizes: Vec<f64>,
    /// 스트리트당 레이즈할 수 있는 횟수.
    pub raise_cap: u32,
    /// 앞 스트리트에서 IP가 마지막으로 벳·레이즈했을 때, OOP가 다음 스트리트에서 먼저 벳하는
    /// 것(동크 벳)을 허용한다.
    pub donk_bet: bool,
    /// 벳이나 레이즈를 하고 남는 칩이 그 직후 팟(건 칩까지 포함, 상대의 콜은 제외)의
    /// 이 비율 이하이면 올인으로 바꾼다.
    pub all_in_threshold: f64,
}

impl Default for BetTree {
    /// 플랍 33%·75%, 턴 50%·100%, 리버 50%·100%·올인. 레이즈는 스트리트당 1회 3배,
    /// 올인 전환은 12%. 동크 벳은 막는다.
    fn default() -> BetTree {
        use BetSize::{AllIn, Pot};
        BetTree {
            flop: vec![Pot(0.33), Pot(0.75)],
            turn: vec![Pot(0.5), Pot(1.0)],
            river: vec![Pot(0.5), Pot(1.0), AllIn],
            raise_sizes: vec![3.0],
            raise_cap: 1,
            donk_bet: false,
            all_in_threshold: 0.12,
        }
    }
}

/// 결정 노드에서 고를 수 있는 행동. 표기는 액션 경로의 한 단계와 같다.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Check,
    /// 팟 대비 비율. `bet75`는 `Bet(0.75)`다.
    Bet(f64),
    /// 상대 벳의 배수. `raise3`은 `Raise(3.0)`이다.
    Raise(f64),
    /// 남은 칩을 모두 거는 벳이나 레이즈.
    AllIn,
    Fold,
    Call,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 0.33 * 100.0 같은 곱셈의 끝자리 오차를 지운다.
        let tidy = |value: f64| (value * 1e6).round() / 1e6;
        match *self {
            Action::Check => f.write_str("check"),
            Action::Bet(size) => write!(f, "bet{}", tidy(size * 100.0)),
            Action::Raise(multiple) => write!(f, "raise{}", tidy(multiple)),
            Action::AllIn => f.write_str("allin"),
            Action::Fold => f.write_str("fold"),
            Action::Call => f.write_str("call"),
        }
    }
}

/// 게임 트리의 한 지점.
pub(crate) enum Node {
    Decision(Decision),
    /// 다음 카드가 깔리는 지점. 자식은 [`unseen`] 순서로 카드마다 하나다.
    Chance(Vec<Node>),
    Terminal(Terminal),
}

impl Node {
    /// 결정 노드의 행동 목록. 다른 노드면 비어 있다.
    pub(crate) fn actions(&self) -> &[Action] {
        match self {
            Node::Decision(decision) => &decision.actions,
            Node::Chance(_) | Node::Terminal(_) => &[],
        }
    }

    /// `is_wanted`인 행동을 따라간 자식 노드.
    pub(crate) fn child(&self, is_wanted: impl Fn(Action) -> bool) -> Option<&Node> {
        let Node::Decision(decision) = self else {
            return None;
        };
        let index = decision.actions.iter().position(|&a| is_wanted(a))?;
        Some(&decision.children[index])
    }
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
        board: &Board,
        hero: Player,
        opponent_reach: &ComboValues,
        out: &mut ComboValues,
    ) {
        let stake = match *self {
            Terminal::Showdown { stake } => {
                board.showdown(opponent_reach, out);
                stake
            }
            Terminal::Fold { folder, stake } => {
                board.compatible_reach(opponent_reach, out);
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

/// 게임 트리를 만든다. 보드가 4장이면 턴부터, 5장이면 리버만 만든다.
/// 칩은 모두 시작 팟 대비 비율이며 `stack`은 유효 스택이다. `previous_aggressor`는 첫 스트리트
/// 바로 앞에서 마지막으로 벳·레이즈한 플레이어다.
pub(crate) fn game_tree(
    tree: &BetTree,
    stack: f64,
    board: CardSet,
    previous_aggressor: Option<Player>,
) -> Node {
    let street = if board.len() < 5 {
        Street::Turn {
            river_cards: unseen(board).count(),
        }
    } else {
        Street::River
    };
    let betting = Betting {
        tree,
        street,
        pot: 1.0,
        stack,
        oop_may_bet_first: may_bet_first(tree, previous_aggressor),
    };
    betting.open(Player::Oop)
}

/// OOP가 스트리트를 벳으로 시작할 수 있는지. 앞 스트리트의 공격자가 IP일 때의 벳만 동크 벳이다.
fn may_bet_first(tree: &BetTree, previous_aggressor: Option<Player>) -> bool {
    tree.donk_bet || previous_aggressor != Some(Player::Ip)
}

#[derive(Clone, Copy)]
enum Street {
    /// `river_cards`는 리버에 깔릴 수 있는 카드 수다.
    Turn {
        river_cards: usize,
    },
    River,
}

/// 한 스트리트의 베팅 규칙. 칩은 이 스트리트를 시작할 때가 기준이다.
struct Betting<'a> {
    tree: &'a BetTree,
    street: Street,
    pot: f64,
    /// 남은 유효 스택.
    stack: f64,
    oop_may_bet_first: bool,
}

/// 벳을 받은 차례의 상황. `own`과 `theirs`는 이 스트리트에서 각자 건 칩이다.
#[derive(Clone, Copy)]
struct Facing {
    player: Player,
    own: f64,
    theirs: f64,
    raises: u32,
}

impl Betting<'_> {
    /// 아직 아무도 벳하지 않은 `player`의 차례.
    fn open(&self, player: Player) -> Node {
        let check = match player {
            Player::Oop => self.open(Player::Ip),
            Player::Ip => self.close(0.0, None),
        };
        let sizes = match self.street {
            Street::Turn { .. } => &self.tree.turn,
            Street::River => &self.tree.river,
        };
        let sizes = if player == Player::Oop && !self.oop_may_bet_first {
            &[]
        } else {
            sizes.as_slice()
        };
        let bets = sizes.iter().map(|&size| match size {
            BetSize::Pot(fraction) => (Action::Bet(fraction), fraction * self.pot),
            BetSize::AllIn => (Action::AllIn, self.stack),
        });
        let mut branches = vec![(Action::Check, check)];
        branches.extend(self.wagers(bets, 0.0, |amount| Facing {
            player: player.opponent(),
            own: 0.0,
            theirs: amount,
            raises: 0,
        }));
        Decision::node(player, branches)
    }

    /// 두 플레이어가 `matched`씩 걸고 이 스트리트를 마친 뒤. `aggressor`는 이 스트리트에서
    /// 마지막으로 벳·레이즈한 플레이어다.
    fn close(&self, matched: f64, aggressor: Option<Player>) -> Node {
        let pot = self.pot + 2.0 * matched;
        let Street::Turn { river_cards } = self.street else {
            return showdown(pot);
        };
        let stack = self.stack - matched;
        let river = Betting {
            tree: self.tree,
            street: Street::River,
            pot,
            stack,
            oop_may_bet_first: may_bet_first(self.tree, aggressor),
        };
        let children = (0..river_cards)
            .map(|_| {
                // 올인했으면 남은 카드만 깔고 쇼다운한다.
                if stack > 0.0 {
                    river.open(Player::Oop)
                } else {
                    showdown(pot)
                }
            })
            .collect();
        Node::Chance(children)
    }

    /// 벳이나 레이즈를 받은 차례.
    fn facing(&self, at: Facing) -> Node {
        let fold = Terminal::Fold {
            folder: at.player,
            stake: self.pot / 2.0 + at.own,
        };
        let mut branches = vec![
            (Action::Fold, Node::Terminal(fold)),
            (
                Action::Call,
                self.close(at.theirs, Some(at.player.opponent())),
            ),
        ];
        if at.raises < self.tree.raise_cap && at.theirs < self.stack {
            let raises = self
                .tree
                .raise_sizes
                .iter()
                .map(|&multiple| (Action::Raise(multiple), multiple * at.theirs));
            branches.extend(self.wagers(raises, at.theirs, |amount| Facing {
                player: at.player.opponent(),
                own: at.theirs,
                theirs: amount,
                raises: at.raises + 1,
            }));
        }
        Decision::node(at.player, branches)
    }

    /// 벳·레이즈 후보마다의 가지. `amounts`는 거는 쪽이 이 스트리트에서 걸게 되는 총액이고,
    /// `called`는 상대가 이미 건 칩, `facing`은 총액을 받아 그 벳을 받는 쪽의 상황을 만든다.
    /// 스택을 넘거나 올인 전환 기준에 걸리면 올인이 되고, 액수가 같은 가지는 하나만 남긴다.
    fn wagers(
        &self,
        amounts: impl Iterator<Item = (Action, f64)>,
        called: f64,
        facing: impl Fn(f64) -> Facing,
    ) -> Vec<(Action, Node)> {
        let mut used = Vec::new();
        let mut branches = Vec::new();
        for (action, amount) in amounts {
            let pot_after = self.pot + called + amount;
            // 경계값이 부동소수점 오차로 어긋나지 않게 아주 작은 여유를 둔다.
            let limit = self.tree.all_in_threshold * pot_after + 1e-9;
            let (action, amount) = if self.stack - amount > limit {
                (action, amount)
            } else {
                (Action::AllIn, self.stack)
            };
            if !used.contains(&amount) {
                used.push(amount);
                branches.push((action, self.facing(facing(amount))));
            }
        }
        branches
    }
}

/// 팟이 `pot`인 쇼다운.
fn showdown(pot: f64) -> Node {
    Node::Terminal(Terminal::Showdown { stake: pot / 2.0 })
}
