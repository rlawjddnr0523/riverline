//! 푼 스팟에서 핸드 클래스 쌍마다의 값.
//!
//! 프리플랍은 플랍 이후를 클래스 쌍마다의 값 하나로 본다([`FlopValueTable`]). 여기서는 두 플레이어가
//! 푼 스팟의 평균 전략을 쓸 때의 그 값을 구한다.
//!
//! 두 플레이어의 모든 콤보가 도달 확률 1로 시작한다고 보고 트리를 한 번 내려간다. 시작 레인지의
//! 가중치는 넣지 않으므로 전략을 거쳐서만 값에 영향을 준다. 종료 노드마다 두 콤보의 도달 확률의
//! 곱에 손익을 곱해 클래스 쌍의 칸에 더하면, 칸마다 그 콤보 쌍 전체의 값의 합이 된다.
//!
//! 수트만 다른 카드는 대표 하나만 계산해 장수를 곱한다. 수트를 바꿔도 콤보의 클래스는 그대로라,
//! 클래스 단위의 합은 대표와 같다.
//!
//! [`FlopValueTable`]: crate::FlopValueTable

use rayon::prelude::*;

use crate::board::{Board, Payoff, Rows};
use crate::card::CardSet;
use crate::combo::Combo;
use crate::hand_class::HandClass;
use crate::spot::Player;
use crate::tables::View;
use crate::tree::Layout;
use crate::values::{Scratch, add, zeros};

const CLASSES: usize = HandClass::COUNT;

/// 클래스 쌍 하나의 값.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct ClassPairValue {
    /// 보드와도 서로도 카드가 겹치지 않는 콤보 쌍의 수. 레인지와는 상관없다. 0이면 이 보드에서
    /// 나올 수 없는 쌍이다.
    pub pairs: u32,
    /// 이 콤보 쌍들에 같은 비중을 둔, 루트부터의 기대값(칩)의 평균.
    ///
    /// [`ComboStrategy::ev`](crate::ComboStrategy::ev)처럼 지금 폴드하면 0이고 두 플레이어의 값을
    /// 더하면 시작 팟이다. `pairs`가 0이거나, 이 콤보 쌍 중 하나라도 시작 레인지에 없는 콤보가
    /// 있으면 `None`이다.
    pub ev: Option<f64>,
}

/// 푼 스팟 하나에서 클래스 쌍마다 구한 한 플레이어의 값.
#[derive(Clone, PartialEq, Debug)]
pub struct ClassValues {
    /// 누구의 값인지.
    player: Player,
    starting_pot: f64,
    effective_stack: f64,
    /// IP의 클래스, OOP의 클래스 순.
    cells: Vec<ClassPairValue>,
}

impl ClassValues {
    /// `cell(IP의 클래스, OOP의 클래스)`로 칸을 채운다. 저장해 둔 값을 되살리거나 풀이를 대신할 값을
    /// 넣을 때 쓴다.
    pub fn from_fn(
        player: Player,
        starting_pot: f64,
        effective_stack: f64,
        mut cell: impl FnMut(HandClass, HandClass) -> ClassPairValue,
    ) -> ClassValues {
        let mut cells = Vec::with_capacity(CLASSES * CLASSES);
        for ip in HandClass::all() {
            for oop in HandClass::all() {
                cells.push(cell(ip, oop));
            }
        }
        ClassValues {
            player,
            starting_pot,
            effective_stack,
            cells,
        }
    }

    /// 누구의 값인지.
    pub fn player(&self) -> Player {
        self.player
    }

    /// 스팟의 시작 팟(칩).
    pub fn starting_pot(&self) -> f64 {
        self.starting_pot
    }

    /// 스팟의 유효 스택(칩).
    pub fn effective_stack(&self) -> f64 {
        self.effective_stack
    }

    /// 인자의 순서는 [`FlopValueTable::sb_value`](crate::FlopValueTable::sb_value)와 같다. IP가
    /// SB, OOP가 BB다.
    pub fn get(&self, ip: HandClass, oop: HandClass) -> ClassPairValue {
        self.cells[ip.index() * CLASSES + oop.index()]
    }
}

/// `root`는 푼 스팟의 루트이고 `cards`는 그 보드다. `effective_stack`은 결과에 적기만 한다.
pub(crate) fn class_values(
    root: View,
    layout: &Layout,
    cards: CardSet,
    player: Player,
    starting_pot: f64,
    effective_stack: f64,
) -> ClassValues {
    let opponent = player.opponent();
    let classes_of = |player| -> Vec<HandClass> {
        let combos = layout.combos(player).iter();
        combos.map(|&combo| HandClass::from(combo)).collect()
    };
    let (own, theirs) = (classes_of(player), classes_of(opponent));

    let classes = Classes { own, theirs };
    let reaches = [player, opponent].map(|player| vec![1.0; layout.width(player)]);
    let mut sums = ClassSums::new();
    add_street(
        root,
        player,
        &classes,
        reaches.each_ref().map(Vec::as_slice),
        1.0,
        true,
        &mut sums,
    );

    let all = pair_counts(cards, |_, _| true);
    let in_ranges = pair_counts(cards, |player, combo| layout.slot(player, combo).is_some());
    let mut cells = Vec::with_capacity(CLASSES * CLASSES);
    for ip in 0..CLASSES {
        for oop in 0..CLASSES {
            let (own, theirs) = match player {
                Player::Ip => (ip, oop),
                Player::Oop => (oop, ip),
            };
            let pairs = all[ip][oop];
            let known = pairs > 0 && in_ranges[ip][oop] == pairs;
            cells.push(ClassPairValue {
                pairs,
                ev: known.then(|| (sums.row(own)[theirs] / f64::from(pairs) + 0.5) * starting_pot),
            });
        }
    }
    ClassValues {
        player,
        starting_pot,
        effective_stack,
        cells,
    }
}

/// 칸 번호마다의 클래스. 값을 구하는 플레이어와 상대의 것이다.
struct Classes {
    own: Vec<HandClass>,
    theirs: Vec<HandClass>,
}

/// 내 클래스, 상대의 클래스 순으로 적은 콤보 쌍의 값의 합. 시작 팟을 절반씩 낸 것으로 본 손익이고
/// 시작 팟 대비 비율이다.
struct ClassSums(Vec<f64>);

impl ClassSums {
    fn new() -> ClassSums {
        ClassSums(zeros(CLASSES * CLASSES))
    }

    fn row(&self, own: usize) -> &[f64] {
        &self.0[own * CLASSES..][..CLASSES]
    }

    fn row_mut(&mut self, own: usize) -> &mut [f64] {
        &mut self.0[own * CLASSES..][..CLASSES]
    }
}

/// `at`의 스트리트와 그 뒤 스트리트들의 종료 노드에서 `player`가 얻는 양을 `sums`에 더한다.
///
/// `reaches`는 이 스트리트까지 온 도달 확률이고 `player`, 상대 순이며 칸 순서다. `share`는 여기까지
/// 깔린 카드가 나올 확률에 수트만 다른 카드의 장수를 곱한 것이다. `parallel`이면 다음 카드마다 나눠
/// 계산한다. 그때도 더하는 순서는 같아서 결과가 스레드 수와 상관없다.
fn add_street(
    at: View,
    player: Player,
    classes: &Classes,
    reaches: [&[f64]; 2],
    share: f64,
    parallel: bool,
    sums: &mut ClassSums,
) {
    let board = at.board;
    let routes = &at.street.routes;
    let players = [player, player.opponent()];
    let is_river = board.is_river();
    if is_river && players.iter().any(|&player| board.width(player) == 0) {
        return;
    }
    let reaches: [(Scratch, usize); 2] = std::array::from_fn(|side| {
        let (player, reach) = (players[side], reaches[side]);
        let table = at.strategy_sums(player);
        if is_river {
            let reach = board.to_board_order(player, reach);
            (routes.reaches(player, table, &reach), reach.len())
        } else {
            (routes.reaches(player, table, reach), reach.len())
        }
    });
    let rows = reaches.each_ref().map(|(values, width)| Rows {
        values,
        width: *width,
    });

    let mut settled = Vec::new();
    let mut dealt = Vec::new();
    for end in routes.ends() {
        let reaches: [&[f64]; 2] = std::array::from_fn(|side| end.reach(players[side], rows[side]));
        if let Some(terminal) = end.terminal() {
            let (payoff, stake) = terminal.payoff(player);
            settled.push((payoff, stake * share, reaches));
        } else {
            dealt.push(reaches);
        }
    }
    add_terminals(board, player, classes, &settled, sums);

    let deals = board.deals();
    let mut copies = vec![0.0; board.runouts().len()];
    for deal in deals {
        copies[deal.computed] += 1.0;
    }
    let runouts = dealt
        .into_iter()
        .zip(routes.chances())
        .flat_map(|(reaches, chance)| {
            let next = at.runouts(chance).into_iter().zip(&copies);
            // 두 플레이어의 홀카드 네 장은 깔릴 수 없다.
            next.map(move |(next, copies)| {
                (next, reaches, share * copies / (deals.len() - 4) as f64)
            })
        });
    if parallel {
        let runouts: Vec<_> = runouts.collect();
        let parts: Vec<ClassSums> = runouts
            .into_par_iter()
            .map(|(next, reaches, share)| {
                let mut sums = ClassSums::new();
                add_street(next, player, classes, reaches, share, false, &mut sums);
                sums
            })
            .collect();
        for part in parts {
            add(&mut sums.0, &part.0);
        }
    } else {
        for (next, reaches, share) in runouts {
            add_street(next, player, classes, reaches, share, false, sums);
        }
    }
}

/// 종료 노드 하나. 무엇이 손익을 정하는지, 이겼을 때 얻는 양, `player`와 상대의 도달 확률이다.
/// 도달 확률은 리버면 보드 순서, 아니면 칸 순서다.
type Settled<'a> = (Payoff, f64, [&'a [f64]; 2]);

/// 보드와 겹치지 않는 콤보.
struct Held {
    class: usize,
    cards: [u8; 2],
    /// 핸드 랭크가 같은 묶음의 순번. 약한 순이고, 리버가 아니면 모두 0이다.
    tie: u32,
}

/// 한 보드의 종료 노드들에서 `player`가 얻는 양을 `sums`에 더한다.
///
/// 카드가 겹치는 콤보 쌍까지 모두 더한 뒤 겹치는 쌍을 뺀다. 앞의 합은 상대를 클래스 단위로 모아
/// 한꺼번에 구할 수 있고, 겹치는 쌍은 전체의 1/10도 되지 않는다.
fn add_terminals(
    board: &Board,
    player: Player,
    classes: &Classes,
    terminals: &[Settled],
    sums: &mut ClassSums,
) {
    if terminals.is_empty() {
        return;
    }
    let players = [player, player.opponent()];
    let [own, theirs]: [Vec<Held>; 2] = std::array::from_fn(|side| {
        let classes = [&classes.own, &classes.theirs][side];
        board
            .held(players[side])
            .map(|(slot, cards, tie)| Held {
                class: classes[slot].index(),
                cards,
                tie,
            })
            .collect()
    });
    let [fixed, showdown] = [Payoff::Fixed, Payoff::Showdown].map(|kind| {
        let mut reaches = PairReaches::new([own.len(), theirs.len()]);
        for &(payoff, stake, [own_reach, their_reach]) in terminals {
            if payoff != kind {
                continue;
            }
            if board.is_river() {
                reaches.push(stake, own_reach, their_reach);
            } else {
                let [own_reach, their_reach] =
                    [(player, own_reach), (player.opponent(), their_reach)]
                        .map(|(player, reach)| board.to_board_order(player, reach));
                reaches.push(stake, &own_reach, &their_reach);
            }
        }
        reaches
    });

    for index in 0..fixed.count {
        let mut per_class = [0.0; CLASSES];
        for (combo, reach) in theirs.iter().zip(fixed.theirs(index)) {
            per_class[combo.class] += reach;
        }
        add_products(own.iter().zip(fixed.own(index)), &per_class, sums);
    }
    for index in 0..showdown.count {
        // 이기는 상대의 합에서 지는 상대의 합을 뺀 것. 내 핸드가 강해질 때마다 고친다.
        let mut per_class = [0.0; CLASSES];
        for (combo, reach) in theirs.iter().zip(showdown.theirs(index)) {
            per_class[combo.class] -= reach;
        }
        let mut weaker = theirs.iter().zip(showdown.theirs(index)).peekable();
        let mut not_stronger = theirs.iter().zip(showdown.theirs(index)).peekable();
        let mut start = 0;
        for tie in own.chunk_by(|a, b| a.tie == b.tie) {
            let rank = tie[0].tie;
            while let Some((combo, reach)) = weaker.next_if(|(combo, _)| combo.tie < rank) {
                per_class[combo.class] += reach;
            }
            while let Some((combo, reach)) = not_stronger.next_if(|(combo, _)| combo.tie <= rank) {
                per_class[combo.class] += reach;
            }
            let reach = showdown.own(index).skip(start);
            add_products(tie.iter().zip(reach), &per_class, sums);
            start += tie.len();
        }
    }
    subtract_blocked(&own, &theirs, &fixed, &showdown, sums);
}

/// `own`의 콤보마다 도달 확률에 `per_class`를 곱해 그 클래스의 행에 더한다.
fn add_products<'a>(
    own: impl Iterator<Item = (&'a Held, f64)>,
    per_class: &[f64; CLASSES],
    sums: &mut ClassSums,
) {
    // 같은 클래스의 콤보는 도달 확률을 먼저 더해 한 번만 곱한다.
    let mut reaches = [0.0; CLASSES];
    let mut found = [0u8; CLASSES];
    let mut count = 0;
    for (combo, reach) in own {
        if reaches[combo.class] == 0.0 && reach != 0.0 {
            found[count] = combo.class as u8;
            count += 1;
        }
        reaches[combo.class] += reach;
    }
    for &class in &found[..count] {
        let class = usize::from(class);
        for (sum, value) in sums.row_mut(class).iter_mut().zip(per_class) {
            *sum += reaches[class] * value;
        }
    }
}

/// 카드를 함께 쓰는 콤보 쌍이 더해진 것을 되돌린다.
fn subtract_blocked(
    own: &[Held],
    theirs: &[Held],
    fixed: &PairReaches,
    showdown: &PairReaches,
    sums: &mut ClassSums,
) {
    let mut by_card = vec![Vec::new(); 52];
    for (index, combo) in theirs.iter().enumerate() {
        for card in combo.cards {
            by_card[usize::from(card)].push(index);
        }
    }
    for (index, combo) in own.iter().enumerate() {
        let row = sums.row_mut(combo.class);
        for (nth, card) in combo.cards.into_iter().enumerate() {
            for &other in &by_card[usize::from(card)] {
                let their = &theirs[other];
                if nth == 1 && their.cards == combo.cards {
                    // 같은 콤보는 첫 카드에서 이미 뺐다.
                    continue;
                }
                let sign = f64::from(combo.tie.cmp(&their.tie) as i8);
                let value = fixed.product(index, other) + sign * showdown.product(index, other);
                row[their.class] -= value;
            }
        }
    }
}

/// 나란히 곱하는 종료 노드의 수.
const LANES: usize = 4;

/// 종류가 같은 종료 노드들의 도달 확률. 콤보마다 종료 노드 [`LANES`]개씩 묶어 담아, 콤보 쌍 하나의
/// 합을 메모리 두 곳만 읽고 구한다.
struct PairReaches {
    /// 종료 노드의 수.
    count: usize,
    /// 내 콤보마다 도달 확률에 얻는 양을 곱한 것과, 상대 콤보마다 도달 확률. 묶음, 콤보 순이다.
    blocks: Vec<[Vec<[f64; LANES]>; 2]>,
    combos: [usize; 2],
}

impl PairReaches {
    fn new(combos: [usize; 2]) -> PairReaches {
        PairReaches {
            count: 0,
            blocks: Vec::new(),
            combos,
        }
    }

    /// 도달 확률은 보드 순서다.
    fn push(&mut self, stake: f64, own: &[f64], theirs: &[f64]) {
        let lane = self.count % LANES;
        if lane == 0 {
            self.blocks
                .push(self.combos.map(|len| vec![[0.0; LANES]; len]));
        }
        self.count += 1;
        let [own_block, their_block] = self.blocks.last_mut().expect("방금 채웠다");
        for (block, reach) in own_block.iter_mut().zip(own) {
            block[lane] = reach * stake;
        }
        for (block, reach) in their_block.iter_mut().zip(theirs) {
            block[lane] = *reach;
        }
    }

    /// `index`번째 종료 노드의 내 도달 확률에 얻는 양을 곱한 것. 보드 순서다.
    fn own(&self, index: usize) -> impl Iterator<Item = f64> {
        let [own, _] = &self.blocks[index / LANES];
        own.iter().map(move |block| block[index % LANES])
    }

    /// `index`번째 종료 노드의 상대의 도달 확률. 보드 순서다.
    fn theirs(&self, index: usize) -> impl Iterator<Item = f64> {
        let [_, theirs] = &self.blocks[index / LANES];
        theirs.iter().map(move |block| block[index % LANES])
    }

    /// 내 `own`번째 콤보와 상대의 `other`번째 콤보로 모든 종료 노드의 곱을 더한 것.
    #[inline(always)]
    fn product(&self, own: usize, other: usize) -> f64 {
        let mut sums = [0.0; LANES];
        for [own_block, their_block] in &self.blocks {
            let (own, their) = (&own_block[own], &their_block[other]);
            for lane in 0..LANES {
                sums[lane] += own[lane] * their[lane];
            }
        }
        (sums[0] + sums[1]) + (sums[2] + sums[3])
    }
}

/// `counts`에 든 콤보만으로, 보드와도 서로도 겹치지 않는 콤보 쌍의 수. IP의 클래스, OOP의 클래스
/// 순이다.
fn pair_counts(board: CardSet, counts: impl Fn(Player, Combo) -> bool) -> Vec<[u32; CLASSES]> {
    let combos = |player| -> Vec<(usize, Combo)> {
        (0..Combo::COUNT)
            .filter_map(Combo::from_index)
            .filter(|&combo| !combo.overlaps(board) && counts(player, combo))
            .map(|combo| (HandClass::from(combo).index(), combo))
            .collect()
    };
    let oops = combos(Player::Oop);
    let mut pairs = vec![[0; CLASSES]; CLASSES];
    for (ip_class, ip) in combos(Player::Ip) {
        let held: CardSet = ip.cards().into_iter().collect();
        for &(oop_class, oop) in &oops {
            pairs[ip_class][oop_class] += u32::from(!oop.overlaps(held));
        }
    }
    pairs
}
