//! 게임 트리의 모양과 콤보의 칸 배치.

use std::fmt;
use std::ops::Range;

use crate::board::{Board, Payoff};
use crate::card::CardSet;
use crate::combo::Combo;
use crate::routes::Routes;
use crate::spot::Player;
use crate::symmetry::Boards;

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

/// 한 스트리트의 베팅 트리와 그 뒤의 스트리트들.
///
/// 어느 카드가 깔려도 베팅의 모양은 같으므로 보드마다 만들지 않고 하나를 함께 쓴다. 보드마다
/// 다른 것은 누적값뿐이고 [`tables`](crate::tables)가 따로 담는다.
pub(crate) struct Street {
    pub(crate) root: Node,
    /// `root`에서 이 스트리트의 끝 지점들까지 가는 길.
    pub(crate) routes: Routes,
    /// 찬스 노드마다, 카드가 깔린 뒤의 스트리트. [`Node::Chance`]의 순번 순이다.
    next: Vec<Street>,
    /// 보드 하나에서의 크기. 순번은 더 깔린 카드의 수이고, 0은 이 스트리트 자신이다.
    shapes: [Shape; 3],
}

/// 보드 하나에 있는 노드와 누적값의 수.
#[derive(Clone, Copy, Default)]
struct Shape {
    nodes: usize,
    decision_nodes: usize,
    /// 플레이어마다, 결정 노드들의 액션 수의 합. 액션마다 regret과 strategy가 콤보 수만큼씩 있다.
    rows: [usize; 2],
}

impl Shape {
    fn add(&mut self, other: Shape) {
        self.nodes += other.nodes;
        self.decision_nodes += other.decision_nodes;
        for (rows, other) in self.rows.iter_mut().zip(other.rows) {
            *rows += other;
        }
    }
}

/// 트리의 크기.
#[derive(Default)]
pub(crate) struct TreeSize {
    pub(crate) nodes: usize,
    pub(crate) decision_nodes: usize,
    /// 누적값의 수.
    pub(crate) table_len: usize,
}

/// 게임 트리의 한 지점.
pub(crate) enum Node {
    Decision(Decision),
    /// 다음 카드가 깔리는 지점. 이 스트리트의 찬스 노드 중 몇 번째인지다.
    Chance(usize),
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
}

impl Street {
    fn new(mut root: Node, next: Vec<Street>) -> Street {
        let mut own = Shape::default();
        place(&mut root, &mut own);
        let mut shapes = [own, Shape::default(), Shape::default()];
        for street in &next {
            shapes[1].add(street.shapes[0]);
            shapes[2].add(street.shapes[1]);
        }
        Street {
            routes: Routes::new(&root),
            root,
            next,
            shapes,
        }
    }

    /// 이 스트리트에서 `player`의 결정 노드들의 액션 수의 합.
    pub(crate) fn rows(&self, player: Player) -> usize {
        self.shapes[0].rows[player.index()]
    }

    /// `index`번째 찬스 노드 다음의 스트리트.
    pub(crate) fn next(&self, index: usize) -> &Street {
        &self.next[index]
    }

    /// 찬스 노드마다, 카드가 깔린 뒤의 스트리트. 끝 지점들을 차례로 만나는 순서와 같다.
    pub(crate) fn next_streets(&self) -> &[Street] {
        &self.next
    }

    /// 이 스트리트와 그 뒤 스트리트 전체의 크기. `boards`는 이 스트리트의 보드에서
    /// [`Runouts::boards`](crate::symmetry::Runouts::boards)다.
    pub(crate) fn size(&self, boards: [Boards; 3]) -> TreeSize {
        let mut size = TreeSize::default();
        for (shape, boards) in self.shapes.iter().zip(boards) {
            size.nodes += shape.nodes * boards.count;
            size.decision_nodes += shape.decision_nodes * boards.count;
            for (rows, width) in shape.rows.iter().zip(boards.widths) {
                size.table_len += 2 * rows * width;
            }
        }
        size
    }

    /// 이 스트리트와 그 뒤 스트리트 전체의 누적값의 수.
    pub(crate) fn table_len(&self, boards: [Boards; 3]) -> usize {
        self.size(boards).table_len
    }

    /// 다음 스트리트들의 누적값에서 `index`번째 찬스 노드의 것이 시작하는 위치.
    pub(crate) fn below_start(&self, index: usize, boards: [Boards; 3]) -> usize {
        let [_, next, after] = boards;
        let below = |street: &Street| street.table_len([next, after, Boards::default()]);
        self.next[..index].iter().map(below).sum()
    }

    /// 이 스트리트의 `node`나 그 아래에 결정 노드가 있는지.
    pub(crate) fn has_decision(&self, node: &Node) -> bool {
        match *node {
            Node::Decision(_) => true,
            Node::Chance(index) => {
                let next = self.next(index);
                next.has_decision(&next.root)
            }
            Node::Terminal(_) => false,
        }
    }
}

/// `node`와 그 아래의 결정 노드에 순회하는 순서대로 누적값의 자리를 정하고 노드를 센다.
fn place(node: &mut Node, shape: &mut Shape) {
    shape.nodes += 1;
    if let Node::Decision(decision) = node {
        shape.decision_nodes += 1;
        let rows = &mut shape.rows[decision.player.index()];
        let start = *rows;
        *rows += decision.actions.len();
        decision.rows = start..*rows;
        for child in &mut decision.children {
            place(child, shape);
        }
    }
}

/// 종료 노드.
///
/// `stake`는 이긴 쪽이 얻고 진 쪽이 잃는 양이며 시작 팟 대비 비율이다.
/// 시작 팟을 절반씩 낸 것으로 보면 두 플레이어의 가치 합이 항상 0이 된다.
#[derive(Clone, Copy)]
pub(crate) enum Terminal {
    Fold { folder: Player, stake: f64 },
    Showdown { stake: f64 },
}

impl Terminal {
    /// `hero`가 상대 콤보마다 얻는 양.
    pub(crate) fn payoff(&self, hero: Player) -> (Payoff, f64) {
        match *self {
            Terminal::Showdown { stake } => (Payoff::Showdown, stake),
            Terminal::Fold { folder, stake } if folder == hero => (Payoff::Fixed, -stake),
            Terminal::Fold { stake, .. } => (Payoff::Fixed, stake),
        }
    }

    /// `hero`의 콤보별 가치를 `out`에 쓴다. 상대의 도달 확률로만 가중한 값이다. 배열은 모두 칸
    /// 순서다.
    pub(crate) fn values(
        &self,
        board: &Board,
        hero: Player,
        opponent_reach: &[f64],
        out: &mut [f64],
    ) {
        let (payoff, stake) = self.payoff(hero);
        board.settle_one(hero, payoff, stake, opponent_reach, out);
    }
}

pub(crate) struct Decision {
    pub(crate) player: Player,
    /// 이 결정 전까지 `player`가 핸드에서 더 낸 칩. 시작 팟 대비 비율이다.
    pub(crate) invested: f64,
    pub(crate) actions: Vec<Action>,
    pub(crate) children: Vec<Node>,
    /// 액션마다, 이 스트리트의 `player`의 누적값에서 몇 번째 행을 쓰는지. 한 행에 콤보마다 하나씩
    /// 있다.
    pub(crate) rows: Range<usize>,
}

impl Decision {
    /// 이 스트리트의 `player`의 누적값에서 이 결정의 것이 있는 위치. 값 배열의 길이가 `width`인
    /// 보드에서다.
    pub(crate) fn entries(&self, width: usize) -> Range<usize> {
        self.rows.start * width..self.rows.end * width
    }
}

/// 값 배열과 누적값의 행이 어떤 콤보를 담는지.
///
/// 플레이어마다 자기 시작 레인지의 콤보만 담는다. 레인지 밖의 콤보는 도달 확률이 0이라 어느
/// 값에도 영향을 주지 않으므로 계산하지 않는다. 플랍과 턴에서는 도달 확률, 가치, 전략, 누적값이
/// 모두 여기서 정한 칸 순서를 쓴다. 리버에서는 [`Board`]의 보드 순서를 쓴다.
pub(crate) struct Layout([PlayerLayout; 2]);

struct PlayerLayout {
    /// 칸 순서로 적은 콤보. 콤보 인덱스 순이다.
    combos: Vec<Combo>,
    /// 레인지에 적은 순서로, 그 콤보의 칸 번호.
    slots: Vec<usize>,
}

impl Layout {
    pub(crate) fn new(oop: &[Combo], ip: &[Combo]) -> Layout {
        Layout([oop, ip].map(|range| {
            let mut combos = range.to_vec();
            combos.sort_unstable_by_key(|combo| combo.index());
            let slots = range
                .iter()
                .map(|&combo| slot_of(&combos, combo).expect("레인지에 있는 콤보다"))
                .collect();
            PlayerLayout { combos, slots }
        }))
    }

    /// `player`의 칸 순서로 적은 콤보들.
    pub(crate) fn combos(&self, player: Player) -> &[Combo] {
        &self.0[player.index()].combos
    }

    /// 칸 순서인 `player`의 값 배열의 길이.
    pub(crate) fn width(&self, player: Player) -> usize {
        self.combos(player).len()
    }

    /// `board`에서 쓰는 `player`의 값 배열의 길이. 리버에서는 보드와 겹치는 콤보를 뺀다.
    pub(crate) fn width_on(&self, board: CardSet, player: Player) -> usize {
        let combos = self.combos(player).iter();
        combos
            .filter(|combo| board.len() < 5 || !combo.overlaps(board))
            .count()
    }

    /// `player`의 레인지에 적은 순서로, 그 콤보의 칸 번호.
    pub(crate) fn slots(&self, player: Player) -> &[usize] {
        &self.0[player.index()].slots
    }

    /// `player`의 레인지에서 `combo`의 칸. 레인지에 없으면 `None`이다.
    pub(crate) fn slot(&self, player: Player, combo: Combo) -> Option<usize> {
        slot_of(self.combos(player), combo)
    }
}

fn slot_of(combos: &[Combo], combo: Combo) -> Option<usize> {
    combos
        .binary_search_by_key(&combo.index(), |c| c.index())
        .ok()
}

/// 베팅 트리를 만든다. `board_len`이 3이면 플랍부터, 4면 턴부터, 5면 리버만 만든다.
/// 칩은 모두 시작 팟 대비 비율이며 `stack`은 유효 스택이다. `previous_aggressor`는 첫 스트리트
/// 바로 앞에서 마지막으로 벳·레이즈한 플레이어다.
pub(crate) fn game_tree(
    tree: &BetTree,
    stack: f64,
    board_len: usize,
    previous_aggressor: Option<Player>,
) -> Street {
    let betting = Betting {
        tree,
        board_len,
        pot: 1.0,
        stack,
        oop_may_bet_first: may_bet_first(tree, previous_aggressor),
    };
    betting.street()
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

    fn street(&self) -> Street {
        let mut next = Vec::new();
        let root = if self.stack > 0.0 {
            self.open(Player::Oop, &mut next)
        } else {
            // 올인했으면 남은 카드만 깔고 쇼다운한다.
            self.close(0.0, None, &mut next)
        };
        Street::new(root, next)
    }

    /// 아직 아무도 벳하지 않은 `player`의 차례. `next`에는 찬스 노드마다 그 뒤의 스트리트를
    /// 더한다.
    fn open(&self, player: Player, next: &mut Vec<Street>) -> Node {
        let check = match player {
            Player::Oop => self.open(Player::Ip, next),
            Player::Ip => self.close(0.0, None, next),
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
        let facing = |amount| Facing {
            player: player.opponent(),
            own: 0.0,
            theirs: amount,
            raises: 0,
        };
        branches.extend(self.wagers(bets, 0.0, facing, next));
        decision(player, self.invested(0.0), branches)
    }

    /// 두 플레이어가 `matched`씩 걸고 이 스트리트를 마친 뒤. `aggressor`는 이 스트리트에서
    /// 마지막으로 벳·레이즈한 플레이어다.
    fn close(&self, matched: f64, aggressor: Option<Player>, next: &mut Vec<Street>) -> Node {
        let pot = self.pot + 2.0 * matched;
        if self.board_len == 5 {
            return Node::Terminal(Terminal::Showdown { stake: pot / 2.0 });
        }
        let after = Betting {
            tree: self.tree,
            board_len: self.board_len + 1,
            pot,
            stack: self.stack - matched,
            oop_may_bet_first: may_bet_first(self.tree, aggressor),
        };
        next.push(after.street());
        Node::Chance(next.len() - 1)
    }

    /// 벳이나 레이즈를 받은 차례.
    fn facing(&self, at: Facing, next: &mut Vec<Street>) -> Node {
        let fold = Terminal::Fold {
            folder: at.player,
            stake: self.pot / 2.0 + at.own,
        };
        let mut branches = vec![
            (Action::Fold, Node::Terminal(fold)),
            (
                Action::Call,
                self.close(at.theirs, Some(at.player.opponent()), next),
            ),
        ];
        if at.raises < self.tree.raise_cap && at.theirs < self.stack {
            let raises = self
                .tree
                .raise_sizes
                .iter()
                .map(|&multiple| (Action::Raise(multiple), multiple * at.theirs));
            let facing = |amount| Facing {
                player: at.player.opponent(),
                own: at.theirs,
                theirs: amount,
                raises: at.raises + 1,
            };
            branches.extend(self.wagers(raises, at.theirs, facing, next));
        }
        decision(at.player, self.invested(at.own), branches)
    }

    /// 벳·레이즈 후보마다의 가지. `amounts`는 거는 쪽이 이 스트리트에서 걸게 되는 총액이고,
    /// `called`는 상대가 이미 건 칩, `facing`은 총액을 받아 그 벳을 받는 쪽의 상황을 만든다.
    /// 스택을 넘거나 올인 전환 기준에 걸리면 올인이 되고, 액수가 같은 가지는 하나만 남긴다.
    fn wagers(
        &self,
        amounts: impl Iterator<Item = (Action, f64)>,
        called: f64,
        facing: impl Fn(f64) -> Facing,
        next: &mut Vec<Street>,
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
                branches.push((action, self.facing(facing(amount), next)));
            }
        }
        branches
    }
}

fn decision(player: Player, invested: f64, branches: Vec<(Action, Node)>) -> Node {
    let (actions, children) = branches.into_iter().unzip();
    Node::Decision(Decision {
        player,
        invested,
        actions,
        children,
        // 스트리트가 다 만들어진 뒤에 `place`가 정한다.
        rows: 0..0,
    })
}
