//! 게임 트리와 노드별 누적값.

use std::fmt;

use crate::board::Board;
use crate::card::CardSet;
use crate::combo::Combo;
use crate::spot::Player;
use crate::symmetry::Runouts;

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
    /// 다음 카드가 깔리는 지점. 자식은 대표 카드마다 하나이고 [`Board::runouts`]와 같은 순서다.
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

    /// 이 노드나 그 아래에 결정 노드가 있는지.
    pub(crate) fn has_decision(&self) -> bool {
        match self {
            Node::Decision(_) => true,
            // 어느 카드가 깔려도 베팅 트리의 모양은 같다.
            Node::Chance(children) => children.first().is_some_and(Node::has_decision),
            Node::Terminal(_) => false,
        }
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
        opponent_reach: &[f64],
        out: &mut [f64],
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
    /// 이 결정 전까지 `player`가 핸드에서 더 낸 칩. 시작 팟 대비 비율이다.
    pub(crate) invested: f64,
    pub(crate) actions: Vec<Action>,
    pub(crate) children: Vec<Node>,
    pub(crate) regrets: ActionTable,
    pub(crate) strategy_sum: ActionTable,
}

/// 값 배열과 누적값 표가 어떤 콤보를 담는지.
///
/// 값 배열의 칸은 두 시작 레인지의 합집합에 든 콤보다. 레인지 밖의 콤보는 도달 확률이 0이라
/// 어느 값에도 영향을 주지 않으므로 계산하지 않는다. 두 플레이어가 같은 칸 번호를 써서, 상대의
/// 같은 콤보를 바로 찾을 수 있다. 누적값은 플레이어마다 자기 레인지의 콤보만 저장한다.
pub(crate) struct Layout {
    /// 콤보 인덱스 순.
    union: Vec<Combo>,
    /// 플레이어마다 레인지 콤보의 칸 번호. 레인지에 적은 순서다.
    oop: Vec<usize>,
    ip: Vec<usize>,
}

impl Layout {
    pub(crate) fn new(oop: &[Combo], ip: &[Combo]) -> Layout {
        let mut union: Vec<Combo> = oop.iter().chain(ip).copied().collect();
        union.sort_unstable_by_key(|combo| combo.index());
        union.dedup();
        let slots = |range: &[Combo]| {
            range
                .iter()
                .map(|combo| {
                    union
                        .binary_search_by_key(&combo.index(), |c| c.index())
                        .expect("합집합에는 두 레인지의 콤보가 모두 있다")
                })
                .collect()
        };
        let (oop, ip) = (slots(oop), slots(ip));
        Layout { union, oop, ip }
    }

    /// 값 배열의 칸 순서로 적은 콤보들. 값 배열의 길이가 이것의 길이다.
    pub(crate) fn union(&self) -> &[Combo] {
        &self.union
    }

    pub(crate) fn slots(&self, player: Player) -> &[usize] {
        match player {
            Player::Oop => &self.oop,
            Player::Ip => &self.ip,
        }
    }
}

/// 액션마다 [`Layout`]의 콤보별 누적값을 한 행씩 이어 담은 표. 행의 길이가 플레이어마다
/// 달라서, 처음 갱신할 때 0으로 채워 만든다.
#[derive(Default)]
pub(crate) struct ActionTable(Vec<f32>);

impl ActionTable {
    /// 액션 `action_count`개, 콤보 `combo_count`개의 행들. 아직 없으면 만든다.
    pub(crate) fn rows_mut(
        &mut self,
        action_count: usize,
        combo_count: usize,
    ) -> impl Iterator<Item = &mut [f32]> {
        if self.0.is_empty() {
            self.0 = vec![0.0; action_count * combo_count];
        }
        self.0.chunks_exact_mut(combo_count)
    }

    /// 콤보마다 양수 값에 비례하는 액션 빈도를 구한다. 양수가 없으면 균등하게 나눈다.
    ///
    /// 결과는 길이 `width`인 값 배열을 액션 순서로 이어 붙인 것이고 `out`의 모든 칸에 쓴다.
    /// `slots`는 저장한 콤보의 칸 번호이며 겹치지 않는다. 나머지 칸의 빈도는 0이다.
    pub(crate) fn frequencies(
        &self,
        action_count: usize,
        slots: &[usize],
        width: usize,
        out: &mut [f64],
    ) {
        debug_assert_eq!(out.len(), action_count * width);
        let uniform = 1.0 / action_count as f64;
        // 저장한 콤보가 모든 칸이면 아래에서 다 쓴다.
        if slots.len() < width {
            out.fill(0.0);
        }
        for (stored, &slot) in slots.iter().enumerate() {
            let value = |action: usize| {
                let index = action * slots.len() + stored;
                f64::from(self.0.get(index).map_or(0.0, |v| v.max(0.0)))
            };
            let sum: f64 = (0..action_count).map(value).sum();
            for (action, row) in out.chunks_exact_mut(width).enumerate() {
                row[slot] = if sum > 0.0 {
                    value(action) / sum
                } else {
                    uniform
                };
            }
        }
    }
}

/// 게임 규칙으로 트리를 만들 때 노드 하나를 만드는 방법. 실제 트리([`Node`])와 크기만 세는
/// [`TreeSize`]가 같은 규칙을 쓴다.
pub(crate) trait TreeNode: Sized {
    fn decision(player: Player, invested: f64, branches: Vec<(Action, Self)>) -> Self;
    /// `runouts`의 카드 중 하나가 깔리는 지점. `child`는 대표 카드 하나 뒤의 트리를 만든다.
    fn chance(runouts: &Runouts, child: impl Fn(&Runouts) -> Self) -> Self;
    fn terminal(terminal: Terminal) -> Self;
}

impl TreeNode for Node {
    fn decision(player: Player, invested: f64, branches: Vec<(Action, Node)>) -> Node {
        let (actions, children): (Vec<_>, Vec<_>) = branches.into_iter().unzip();
        Node::Decision(Decision {
            player,
            invested,
            regrets: ActionTable::default(),
            strategy_sum: ActionTable::default(),
            actions,
            children,
        })
    }

    fn chance(runouts: &Runouts, child: impl Fn(&Runouts) -> Node) -> Node {
        Node::Chance(
            runouts
                .computed
                .iter()
                .map(|(_, after)| child(after))
                .collect(),
        )
    }

    fn terminal(terminal: Terminal) -> Node {
        Node::Terminal(terminal)
    }
}

/// 트리를 만들지 않고 센 크기. 깔리는 카드가 달라도 베팅 트리의 모양은 같아서, 뒤에 깔리는
/// 카드의 구성이 같은 자식은 하나만 세고 그 수를 곱한다.
#[derive(Default)]
pub(crate) struct TreeSize {
    pub(crate) nodes: u64,
    pub(crate) decision_nodes: u64,
    /// 플레이어별 결정 노드의 액션 수 합. OOP, IP 순이다.
    actions: [u64; 2],
}

impl TreeSize {
    fn add(&mut self, other: &TreeSize, times: u64) {
        self.nodes += other.nodes * times;
        self.decision_nodes += other.decision_nodes * times;
        for (actions, other) in self.actions.iter_mut().zip(other.actions) {
            *actions += other * times;
        }
    }

    /// 이 크기의 [`Node`] 트리가 차지하는 바이트 수.
    pub(crate) fn memory_bytes(&self, layout: &Layout) -> u64 {
        // 액션마다 regret과 strategy 누적값 한 행씩이다.
        let entries: u64 = [Player::Oop, Player::Ip]
            .iter()
            .zip(self.actions)
            .map(|(&player, actions)| actions * layout.slots(player).len() as u64)
            .sum();
        let tables = entries * 2 * size_of::<f32>() as u64;
        // 노드마다 따로 잡는 수~수십 KB 블록은 할당기가 더 큰 크기로 올려 준다. macOS에서 잰
        // 최대 25%를 여유로 잡는다. Windows에서는 그만큼 넉넉한 예상이 된다.
        let allocator_slack = tables / 4;
        let actions = self.actions.iter().sum::<u64>() * size_of::<Action>() as u64;
        self.nodes * size_of::<Node>() as u64 + actions + tables + allocator_slack
    }
}

impl TreeNode for TreeSize {
    fn decision(player: Player, _: f64, branches: Vec<(Action, TreeSize)>) -> TreeSize {
        let mut actions = [0; 2];
        actions[usize::from(player == Player::Ip)] = branches.len() as u64;
        let mut size = TreeSize {
            nodes: 1,
            decision_nodes: 1,
            actions,
        };
        for (_, child) in &branches {
            size.add(child, 1);
        }
        size
    }

    fn chance(runouts: &Runouts, child: impl Fn(&Runouts) -> TreeSize) -> TreeSize {
        let mut shapes: Vec<(&Runouts, u64)> = Vec::new();
        for (_, after) in &runouts.computed {
            match shapes.iter_mut().find(|(shape, _)| shape.same_shape(after)) {
                Some((_, count)) => *count += 1,
                None => shapes.push((after, 1)),
            }
        }
        let mut size = TreeSize {
            nodes: 1,
            ..TreeSize::default()
        };
        for (after, count) in shapes {
            size.add(&child(after), count);
        }
        size
    }

    fn terminal(_: Terminal) -> TreeSize {
        TreeSize {
            nodes: 1,
            ..TreeSize::default()
        }
    }
}

/// 게임 트리를 만든다. 보드가 3장이면 플랍부터, 4장이면 턴부터, 5장이면 리버만 만든다.
/// 칩은 모두 시작 팟 대비 비율이며 `stack`은 유효 스택이다. `previous_aggressor`는 첫 스트리트
/// 바로 앞에서 마지막으로 벳·레이즈한 플레이어다. `runouts`는 `board`에서 앞으로 깔릴 카드의
/// 구성이다.
pub(crate) fn game_tree<T: TreeNode>(
    tree: &BetTree,
    stack: f64,
    board: CardSet,
    previous_aggressor: Option<Player>,
    runouts: &Runouts,
) -> T {
    let betting = Betting {
        tree,
        board_len: board.len(),
        pot: 1.0,
        stack,
        oop_may_bet_first: may_bet_first(tree, previous_aggressor),
        runouts,
    };
    betting.open(Player::Oop)
}

/// OOP가 스트리트를 벳으로 시작할 수 있는지. 앞 스트리트의 공격자가 IP일 때의 벳만 동크 벳이다.
fn may_bet_first(tree: &BetTree, previous_aggressor: Option<Player>) -> bool {
    tree.donk_bet || previous_aggressor != Some(Player::Ip)
}

/// 한 스트리트의 베팅 규칙. 칩은 이 스트리트를 시작할 때가 기준이다.
struct Betting<'a> {
    tree: &'a BetTree,
    /// 이 스트리트에 깔린 보드 카드 수. 3이면 플랍, 4면 턴, 5면 리버다.
    board_len: usize,
    pot: f64,
    /// 남은 유효 스택.
    stack: f64,
    oop_may_bet_first: bool,
    /// 이 스트리트 뒤에 깔릴 카드의 구성.
    runouts: &'a Runouts,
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
    /// 이 스트리트에서 `own`을 낸 플레이어가 핸드 전체에서 더 낸 칩. 시작 팟 1을 뺀 나머지는
    /// 앞 스트리트에서 두 플레이어가 똑같이 낸 것이다.
    fn invested(&self, own: f64) -> f64 {
        (self.pot - 1.0) / 2.0 + own
    }

    /// 아직 아무도 벳하지 않은 `player`의 차례.
    fn open<T: TreeNode>(&self, player: Player) -> T {
        let check = match player {
            Player::Oop => self.open(Player::Ip),
            Player::Ip => self.close(0.0, None),
        };
        let sizes = match self.board_len {
            3 => &self.tree.flop,
            4 => &self.tree.turn,
            _ => &self.tree.river,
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
        T::decision(player, self.invested(0.0), branches)
    }

    /// 두 플레이어가 `matched`씩 걸고 이 스트리트를 마친 뒤. `aggressor`는 이 스트리트에서
    /// 마지막으로 벳·레이즈한 플레이어다.
    fn close<T: TreeNode>(&self, matched: f64, aggressor: Option<Player>) -> T {
        let pot = self.pot + 2.0 * matched;
        if self.board_len == 5 {
            return showdown(pot);
        }
        T::chance(self.runouts, |runouts| {
            let next = Betting {
                tree: self.tree,
                board_len: self.board_len + 1,
                pot,
                stack: self.stack - matched,
                oop_may_bet_first: may_bet_first(self.tree, aggressor),
                runouts,
            };
            if next.stack > 0.0 {
                next.open(Player::Oop)
            } else {
                // 올인했으면 남은 카드만 깔고 쇼다운한다.
                next.close(0.0, None)
            }
        })
    }

    /// 벳이나 레이즈를 받은 차례.
    fn facing<T: TreeNode>(&self, at: Facing) -> T {
        let fold = Terminal::Fold {
            folder: at.player,
            stake: self.pot / 2.0 + at.own,
        };
        let mut branches = vec![
            (Action::Fold, T::terminal(fold)),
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
        T::decision(at.player, self.invested(at.own), branches)
    }

    /// 벳·레이즈 후보마다의 가지. `amounts`는 거는 쪽이 이 스트리트에서 걸게 되는 총액이고,
    /// `called`는 상대가 이미 건 칩, `facing`은 총액을 받아 그 벳을 받는 쪽의 상황을 만든다.
    /// 스택을 넘거나 올인 전환 기준에 걸리면 올인이 되고, 액수가 같은 가지는 하나만 남긴다.
    fn wagers<T: TreeNode>(
        &self,
        amounts: impl Iterator<Item = (Action, f64)>,
        called: f64,
        facing: impl Fn(f64) -> Facing,
    ) -> Vec<(Action, T)> {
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
fn showdown<T: TreeNode>(pot: f64) -> T {
    T::terminal(Terminal::Showdown { stake: pot / 2.0 })
}
