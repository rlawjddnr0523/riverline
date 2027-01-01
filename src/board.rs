//! 보드마다 상대 콤보의 도달 확률을 콤보별로 합산한다.

use std::ops::Range;

use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::evaluator::{HandRank, evaluate};
use crate::spot::Player;
use crate::symmetry::{Boards, Deal, Runouts};
use crate::tree::Layout;
use crate::values::{Scratch, add_deals, reach_after_deal, scratch};

/// 보드와 겹치지 않는 콤보. 리버 보드 2천여 개의 목록을 쉬지 않고 훑으므로 캐시에 담기도록
/// 작게 둔다.
struct BoardCombo {
    /// [`Layout`]의 칸 번호. 콤보는 1,326개뿐이다.
    slot: u16,
    /// 두 홀카드의 카드 인덱스.
    cards: [u8; 2],
    /// 상대의 같은 콤보가 상대의 목록에서 몇 번째인지. 상대 레인지에 없으면 목록의 길이다.
    same: u16,
}

/// 플레이어마다 보드와 겹치지 않는 콤보와, 다음에 깔릴 카드들.
///
/// 콤보 목록의 순서를 **보드 순서**라고 부른다. 리버 보드면 핸드 랭크가 약한 순이고 아니면 칸
/// 순서다. 리버에서는 도달 확률, 가치, 전략, 누적값을 모두 보드 순서로 두어, 종료 노드를
/// 계산하는 동안 칸을 찾아다니지 않고 차례대로 읽고 쓴다.
pub(crate) struct Board {
    combos: [Vec<BoardCombo>; 2],
    /// 핸드 랭크가 같은 묶음마다 플레이어별 콤보 수. 약한 순이고, 리버 보드가 아니면 비어 있다.
    ties: Vec<[u16; 2]>,
    /// [`Runouts::boards`]와 같다.
    boards: [Boards; 3],
    /// 다음에 대표 카드가 깔린 보드들. [`Runouts::computed`] 순서이고 리버 보드면 비어 있다.
    runouts: Vec<Board>,
    /// 다음에 깔릴 수 있는 카드마다 하나씩, [`unseen`] 순서다.
    deals: Vec<Deal>,
}

/// `board`에 없는 카드를 카드 인덱스 순으로 낸다.
pub(crate) fn unseen(board: CardSet) -> impl Iterator<Item = Card> {
    (0..52)
        .filter_map(Card::from_index)
        .filter(move |&card| !board.contains(card))
}

impl Board {
    /// `board`는 3장(플랍), 4장(턴) 또는 5장(리버)이다. `runouts`는 `board`에서 앞으로 깔릴
    /// 카드의 구성이다.
    pub(crate) fn new(board: CardSet, layout: &Layout, runouts: &Runouts) -> Board {
        let is_river = board.len() == 5;
        let players = [Player::Oop, Player::Ip];
        let ranked = players.map(|player| {
            let mut ranked: Vec<(Option<HandRank>, usize, Combo)> = layout
                .combos(player)
                .iter()
                .enumerate()
                .filter(|(_, combo)| !combo.overlaps(board))
                .map(|(slot, &combo)| {
                    let mut cards = board;
                    for card in combo.cards() {
                        cards.insert(card);
                    }
                    (is_river.then(|| evaluate(cards)), slot, combo)
                })
                .collect();
            ranked.sort_by_key(|&(rank, _, _)| rank);
            ranked
        });
        let mut ties = Vec::new();
        if is_river {
            let mut ranks: Vec<_> = ranked.iter().flatten().map(|&(rank, _, _)| rank).collect();
            ranks.sort_unstable();
            ranks.dedup();
            let mut rest = ranked.each_ref().map(Vec::as_slice);
            // 보드 수천 개를 만들기 때문에 남는 용량 없이 한 번에 잡는다.
            ties.reserve_exact(ranks.len());
            ties.extend(ranks.iter().map(|rank| {
                rest.each_mut().map(|rest| {
                    let count = rest.iter().take_while(|combo| combo.0 == *rank).count();
                    *rest = &rest[count..];
                    count as u16
                })
            }));
        }
        // 칸마다, 그 콤보가 보드 순서로 몇 번째인지.
        let places = players.map(|player| {
            let list = &ranked[player.index()];
            let mut places = vec![list.len() as u16; layout.width(player)];
            for (place, &(_, slot, _)) in list.iter().enumerate() {
                places[slot] = place as u16;
            }
            places
        });
        let combos = players.map(|player| {
            let opponent = player.opponent();
            let absent = ranked[opponent.index()].len() as u16;
            let combo = |&(_, slot, combo): &(_, usize, Combo)| BoardCombo {
                slot: slot as u16,
                cards: combo.cards().map(|card| card.index() as u8),
                same: layout
                    .slot(opponent, combo)
                    .map_or(absent, |slot| places[opponent.index()][slot]),
            };
            ranked[player.index()].iter().map(combo).collect()
        });
        Board {
            combos,
            ties,
            boards: runouts.boards(),
            runouts: runouts
                .computed
                .iter()
                .map(|(card, after)| {
                    let mut next = board;
                    next.insert(*card);
                    Board::new(next, layout, after)
                })
                .collect(),
            deals: runouts.deals.clone(),
        }
    }

    /// 같은 인자로 [`Board::new`]를 만들 때 차지하는 바이트 수. 수트를 바꾸는 표는 몇백 KB라 뺀다.
    pub(crate) fn memory_bytes(board: CardSet, layout: &Layout, runouts: &Runouts) -> u64 {
        let playable = |player| {
            let combos = layout.combos(player).iter();
            combos.filter(|combo| !combo.overlaps(board)).count()
        };
        let playable = playable(Player::Oop) + playable(Player::Ip);
        // 핸드 랭크를 구하지 않고 묶음 수의 상한인 콤보 수로 센다.
        let ties = if board.len() == 5 { playable } else { 0 };
        let own = size_of::<Board>()
            + playable * size_of::<BoardCombo>()
            + ties * size_of::<[u16; 2]>()
            + runouts.deals.len() * size_of::<Deal>();
        let below: u64 = runouts
            .computed
            .iter()
            .map(|(card, after)| {
                let mut next = board;
                next.insert(*card);
                Board::memory_bytes(next, layout, after)
            })
            .sum();
        own as u64 + below
    }

    pub(crate) fn is_river(&self) -> bool {
        self.runouts.is_empty()
    }

    pub(crate) fn boards(&self) -> [Boards; 3] {
        self.boards
    }

    pub(crate) fn runouts(&self) -> &[Board] {
        &self.runouts
    }

    pub(crate) fn deals(&self) -> &[Deal] {
        &self.deals
    }

    /// 이 보드에서 쓰는 `player`의 값 배열의 길이. 리버면 보드 순서, 아니면 칸 순서인 배열이다.
    pub(crate) fn width(&self, player: Player) -> usize {
        let [own, ..] = self.boards;
        own.widths[player.index()]
    }

    /// 보드와 겹치지 않는 `player`의 콤보마다, 칸 번호와 두 홀카드의 카드 인덱스와 핸드 랭크가 같은
    /// 묶음의 순번. 보드 순서이고, 리버 보드가 아니면 묶음의 순번은 모두 0이다.
    pub(crate) fn held(&self, player: Player) -> impl Iterator<Item = (usize, [u8; 2], u32)> {
        let ties = self.ties.iter().zip(0..);
        let ties = ties.flat_map(move |(tie, index)| {
            std::iter::repeat_n(index, usize::from(tie[player.index()]))
        });
        self.combos[player.index()]
            .iter()
            .zip(ties.chain(std::iter::repeat(0)))
            .map(|(combo, tie)| (usize::from(combo.slot), combo.cards, tie))
    }

    /// 칸 순서인 `player`의 값을 보드 순서로 옮긴다. 보드와 겹치는 콤보의 값은 버린다.
    pub(crate) fn to_board_order(&self, player: Player, values: &[f64]) -> Scratch {
        let combos = self.combos[player.index()].as_slice();
        let mut ordered = scratch(combos.len());
        for (ordered, combo) in ordered.iter_mut().zip(combos) {
            *ordered = values[usize::from(combo.slot)];
        }
        ordered
    }

    /// 보드 순서인 `player`의 값을 칸 순서로 `out`에 옮긴다. 보드와 겹치는 콤보의 값은 0이다.
    pub(crate) fn to_slot_order(&self, player: Player, ordered: &[f64], out: &mut [f64]) {
        out.fill(0.0);
        for (value, combo) in ordered.iter().zip(&self.combos[player.index()]) {
            out[usize::from(combo.slot)] = *value;
        }
    }

    /// 더 벳하지 않고 남은 카드를 모두 깔아 쇼다운한다고 할 때의 [`Board::showdown`] 값.
    pub(crate) fn showdown_over_runouts(
        &self,
        hero: Player,
        opponent_reach: &[f64],
        out: &mut [f64],
    ) {
        if self.is_river() {
            return self.showdown(hero, opponent_reach, out);
        }
        let mut reach = scratch(opponent_reach.len());
        reach_after_deal(opponent_reach, self.deals.len(), &mut reach);
        let mut values = scratch(self.runouts.len() * out.len());
        for (runout, values) in self.runouts.iter().zip(values.chunks_exact_mut(out.len())) {
            runout.showdown_over_runouts(hero, &reach, values);
        }
        add_deals(&values, &self.deals, hero, out);
    }

    /// `hero`의 콤보마다, 겹치는 카드가 없는 상대 콤보의 도달 확률 합을 구한다.
    pub(crate) fn compatible_reach(&self, hero: Player, opponent_reach: &[f64], out: &mut [f64]) {
        self.settle_one(hero, Payoff::Fixed, 1.0, opponent_reach, out);
    }

    /// `hero`의 콤보마다, 이기는 상대 콤보의 도달 확률 합에서 지는 쪽의 합을 뺀 값을 구한다.
    /// 리버 보드에서만 부른다.
    pub(crate) fn showdown(&self, hero: Player, opponent_reach: &[f64], out: &mut [f64]) {
        self.settle_one(hero, Payoff::Showdown, 1.0, opponent_reach, out);
    }

    /// 종료 노드 하나의 콤보별 가치를 구한다. `stake`는 상대 콤보마다 얻는 양이다.
    /// `opponent_reach`와 `out`은 칸 순서다.
    pub(crate) fn settle_one(
        &self,
        hero: Player,
        payoff: Payoff,
        stake: f64,
        opponent_reach: &[f64],
        out: &mut [f64],
    ) {
        let mut lane = Lane::new(0);
        lane.pay(payoff, 0, stake);
        let arrivals = self.arrivals(hero.opponent(), opponent_reach);
        let mut values = scratch(self.combos[hero.index()].len());
        self.settle(hero, &[lane], &arrivals, arrivals.rows(), &mut values);
        self.to_slot_order(hero, &values, out);
    }

    /// `player`의 콤보 중 이 보드까지 온 것들을 고른다. `reach`는 칸 순서다.
    pub(crate) fn arrivals(&self, player: Player, reach: &[f64]) -> Arrivals {
        let all = self.combos[player.index()].as_slice();
        let mut ordered = scratch(all.len());
        let blank = Arrival {
            index: 0,
            cards: [0; 2],
        };
        let mut combos = vec![blank; all.len() + 1];
        // 콤보마다, 그 앞에 있는 콤보 중 몇이 왔는지.
        let mut before = vec![0u16; all.len() + 1];
        let mut count = 0;
        for (index, combo) in all.iter().enumerate() {
            let reach = reach[usize::from(combo.slot)];
            ordered[index] = reach;
            // 왔는지에 따라 갈라지지 않도록, 언제나 적고 왔을 때만 자리를 넘긴다.
            combos[count] = Arrival {
                index: index as u16,
                cards: combo.cards,
            };
            count += usize::from(reach != 0.0);
            before[index + 1] = count as u16;
        }
        combos.truncate(count);

        let mut ties = Vec::with_capacity(self.ties.len() + 2);
        ties.push(ArrivalTie {
            combos: [0; 2],
            draws: [0; 2],
        });
        let (mut own_end, mut end) = (0, 0);
        for tie in &self.ties {
            let (own_start, start) = (own_end, end);
            own_end += tie[player.opponent().index()];
            end += tie[player.index()];
            let combos = [before[usize::from(start)], before[usize::from(end)]];
            if combos[0] < combos[1] {
                ties.push(ArrivalTie {
                    combos,
                    draws: [own_start, own_end],
                });
            }
        }
        ties.push(ArrivalTie {
            combos: [count as u16; 2],
            draws: [own_end; 2],
        });
        Arrivals {
            reach: ordered,
            combos,
            ties,
        }
    }

    /// `lanes`가 가리키는 종료 노드들에서 `hero`의 콤보별 가치를 `out`에 쓴다.
    ///
    /// `out`은 `hero`의 값 배열을 이어 붙인 것이다. `arrivals`는 이 보드까지 온 상대의 콤보이고,
    /// 나머지 콤보는 `reaches`의 모든 행에서 0이다. 배열은 모두 보드 순서다.
    pub(crate) fn settle(
        &self,
        hero: Player,
        lanes: &[Lane],
        arrivals: &Arrivals,
        reaches: Rows,
        out: &mut [f64],
    ) {
        let width = self.combos[hero.index()].len();
        if width == 0 {
            return;
        }
        let mut space = Space {
            by_combo: scratch((reaches.width + 1) * MAX_LANES),
            values: scratch(width * MAX_LANES),
            unused: scratch(width * MAX_LANES),
        };
        for lanes in lanes.chunks(MAX_LANES) {
            let settle = match lanes.len() {
                1 => Board::settle_together::<1>,
                2 => Board::settle_together::<2>,
                _ => Board::settle_together::<MAX_LANES>,
            };
            settle(self, hero, lanes, arrivals, reaches, &mut space, out);
        }
    }

    /// 최대 `N`줄을 나란히 계산한다. 줄마다 더하는 순서는 `N`과 상관없이 같다.
    fn settle_together<const N: usize>(
        &self,
        hero: Player,
        lanes: &[Lane],
        arrivals: &Arrivals,
        reaches: Rows,
        space: &mut Space,
        out: &mut [f64],
    ) {
        let own = self.combos[hero.index()].as_slice();
        // 상대 콤보마다 `N`줄의 도달 확률. 남는 줄은 첫 줄로 채우고 결과를 버린다. 맨 끝의 0은
        // 상대 레인지에 없는 콤보의 것이다.
        let (by_combo, _) = space.by_combo.as_chunks_mut::<N>();
        let rows: [&[f64]; N] =
            std::array::from_fn(|n| reaches.row(lanes.get(n).unwrap_or(&lanes[0]).reach));
        interleave(rows, &mut by_combo[..reaches.width]);
        by_combo[reaches.width] = [0.0; N];
        let by_combo = &by_combo[..=reaches.width];

        let (values, _) = space.values.as_chunks_mut::<N>();
        let values = &mut values[..own.len()];
        let mut sum = ReachSum::<N>::ZERO;
        if lanes.iter().all(|lane| lane.showdown.is_none()) {
            sum.add_all(&arrivals.combos, by_combo);
        } else {
            debug_assert!(self.is_river(), "쇼다운은 리버에서만 한다");
            // 핸드 랭크가 같은 묶음끼리는 무승부라서 묶음 단위로 누적한다. 같은 콤보는 같은
            // 묶음이라 아직 더해지지 않았으므로 되돌릴 것이 없다.
            let mut done = 0;
            for tie in &arrivals.ties {
                let range = done..tie.draws().end;
                for (wins, combo) in values[range.clone()].iter_mut().zip(&own[range]) {
                    *wins = sum.without_blocked(combo.cards);
                }
                sum.add_all(&arrivals.combos[tie.combos()], by_combo);
                done = tie.draws().end;
            }

            let stakes = stakes::<N>(lanes, |lane| lane.showdown);
            let mut losses = ReachSum::<N>::ZERO;
            let mut done = own.len();
            for tie in arrivals.ties.iter().rev() {
                let range = tie.draws().start..done;
                for (value, combo) in values[range.clone()].iter_mut().zip(&own[range]) {
                    let losses = losses.without_blocked(combo.cards);
                    *value = std::array::from_fn(|n| (value[n] - losses[n]) * stakes[n]);
                }
                losses.add_all(&arrivals.combos[tie.combos()], by_combo);
                done = tie.draws().start;
            }
            pay(values, lanes, |lane| lane.showdown, out, &mut space.unused);
        }

        // 이제 `sum`에는 상대의 모든 콤보가 들어 있다.
        if lanes.iter().any(|lane| lane.fixed.is_some()) {
            let stakes = stakes::<N>(lanes, |lane| lane.fixed);
            for (value, combo) in values.iter_mut().zip(own) {
                let compatible = sum.without_blocked(combo.cards);
                // 상대의 같은 콤보는 두 카드 모두에서 빠졌으므로 한 번 되돌린다.
                let same = by_combo[usize::from(combo.same)];
                *value = std::array::from_fn(|n| (compatible[n] + same[n]) * stakes[n]);
            }
            pay(values, lanes, |lane| lane.fixed, out, &mut space.unused);
        }
    }
}

/// [`Board::settle_together`]가 쓰는 임시 배열.
struct Space {
    by_combo: Scratch,
    values: Scratch,
    /// 남는 줄의 결과를 버리는 곳.
    unused: Scratch,
}

/// 줄마다 얻는 양.
fn stakes<const N: usize>(
    lanes: &[Lane],
    payout: impl Fn(&Lane) -> Option<(usize, f64)>,
) -> [f64; N] {
    std::array::from_fn(|n| {
        lanes
            .get(n)
            .and_then(&payout)
            .map_or(0.0, |(_, stake)| stake)
    })
}

/// 줄마다의 배열을 콤보마다의 배열로 바꾼다.
fn interleave<const N: usize>(rows: [&[f64]; N], out: &mut [[f64; N]]) {
    let rows = rows.map(|row| &row[..out.len()]);
    for (k, out) in out.iter_mut().enumerate() {
        for n in 0..N {
            out[n] = rows[n][k];
        }
    }
}

/// 콤보마다 `N`줄씩 구한 가치를 종료 노드마다의 값 배열로 `out`에 나눠 쓴다. 쓸 곳이 없는 줄은
/// `unused`에 쓰고 버린다.
fn pay<const N: usize>(
    values: &[[f64; N]],
    lanes: &[Lane],
    payout: impl Fn(&Lane) -> Option<(usize, f64)>,
    out: &mut [f64],
    unused: &mut [f64],
) {
    let width = values.len();
    let ranges: [Range<usize>; N] = std::array::from_fn(|n| match lanes.get(n).and_then(&payout) {
        Some((index, _)) => index * width..(index + 1) * width,
        None => 0..0,
    });
    let mut rows = out
        .get_disjoint_mut(ranges)
        .expect("종료 노드마다 결과를 쓰는 곳이 다르다");
    for (row, unused) in rows.iter_mut().zip(unused.chunks_exact_mut(width)) {
        if row.is_empty() {
            *row = unused;
        }
    }
    let rows = rows.map(|row| &mut row[..width]);
    for (k, value) in values.iter().enumerate() {
        for n in 0..N {
            rows[n][k] = value[n];
        }
    }
}

/// 한 보드까지 온 상대의 콤보들.
///
/// 풀이가 진행되면 상대가 들고 리버까지 올 수 있는 콤보는 절반도 남지 않는다. 도달 확률이 0이면
/// 더해도 합이 그대로라서 건너뛴다.
pub(crate) struct Arrivals {
    /// 보드 순서로 적은 도달 확률.
    pub(crate) reach: Scratch,
    /// 도달 확률이 0이 아닌 콤보들. 보드 순서다.
    combos: Vec<Arrival>,
    /// 약한 순이다. 양 끝에는 빈 묶음이 있고, 리버 보드가 아니면 그것뿐이다.
    ties: Vec<ArrivalTie>,
}

impl Arrivals {
    /// 온 콤보가 하나도 없는지.
    pub(crate) fn is_empty(&self) -> bool {
        self.combos.is_empty()
    }

    fn rows(&self) -> Rows<'_> {
        Rows {
            values: &self.reach,
            width: self.reach.len(),
        }
    }
}

#[derive(Clone, Copy)]
struct Arrival {
    /// 상대의 보드 순서로 몇 번째인지.
    index: u16,
    cards: [u8; 2],
}

/// 핸드 랭크가 같은 상대 콤보들.
struct ArrivalTie {
    /// [`Arrivals::combos`]에서 시작과 끝.
    combos: [u16; 2],
    /// 이 콤보들과 무승부인 내 콤보들. 보드 순서에서 시작과 끝이다.
    draws: [u16; 2],
}

impl ArrivalTie {
    fn combos(&self) -> Range<usize> {
        let [start, end] = self.combos.map(usize::from);
        start..end
    }

    fn draws(&self) -> Range<usize> {
        let [start, end] = self.draws.map(usize::from);
        start..end
    }
}

/// 길이가 `width`인 값 배열을 이어 붙인 것.
#[derive(Clone, Copy)]
pub(crate) struct Rows<'a> {
    pub(crate) values: &'a [f64],
    pub(crate) width: usize,
}

impl<'a> Rows<'a> {
    pub(crate) fn row(self, index: usize) -> &'a [f64] {
        &self.values[index * self.width..][..self.width]
    }
}

/// 한꺼번에 나란히 계산하는 줄 수의 상한.
const MAX_LANES: usize = 4;

/// 종료 노드에서 무엇이 가치를 정하는지.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Payoff {
    /// 폴드. 맞붙을 수 있는 상대 콤보마다 같은 양을 얻거나 잃는다.
    Fixed,
    Showdown,
}

/// 상대의 도달 확률이 같은 종료 노드들. 폴드의 합은 쇼다운을 계산하면서 함께 나온다.
pub(crate) struct Lane {
    /// 상대의 도달 확률 배열의 순번.
    pub(crate) reach: usize,
    /// 결과 배열의 순번과, 이겼을 때 얻는 양.
    pub(crate) showdown: Option<(usize, f64)>,
    /// 결과 배열의 순번과, 얻는 양. 폴드한 쪽이면 음수다.
    pub(crate) fixed: Option<(usize, f64)>,
}

impl Lane {
    pub(crate) fn new(reach: usize) -> Lane {
        Lane {
            reach,
            showdown: None,
            fixed: None,
        }
    }

    /// 종료 노드 하나를 더한다. 같은 종류가 이미 있으면 더하지 않고 `false`를 돌려준다.
    pub(crate) fn pay(&mut self, payoff: Payoff, index: usize, stake: f64) -> bool {
        let place = match payoff {
            Payoff::Showdown => &mut self.showdown,
            Payoff::Fixed => &mut self.fixed,
        };
        let free = place.is_none();
        if free {
            *place = Some((index, stake));
        }
        free
    }

    /// 나란히 계산할 줄을 고르는 순서. 폴드만 있는 줄, 둘 다 있는 줄, 쇼다운만 있는 줄 순으로
    /// 모으면 폴드와 쇼다운을 훑는 횟수가 모두 가장 적다.
    pub(crate) fn order(&self) -> (bool, bool) {
        (self.showdown.is_some(), self.fixed.is_none())
    }
}

/// 상대 콤보의 도달 확률 누적합 `N`줄. 블로커 보정을 위해 카드별 합도 함께 센다.
struct ReachSum<const N: usize> {
    total: [f64; N],
    /// 카드 인덱스는 52 미만이다. 2의 거듭제곱으로 잡으면 범위 검사가 사라진다.
    by_card: [[f64; N]; 64],
}

impl<const N: usize> ReachSum<N> {
    const ZERO: ReachSum<N> = ReachSum {
        total: [0.0; N],
        by_card: [[0.0; N]; 64],
    };

    /// `combos`를 차례로 더한다. `reaches`는 상대의 보드 순서다.
    ///
    /// 도달 확률을 값으로 꺼내고 합을 배열째 다시 써야 벡터 연산으로 번역된다. 참조로 두면
    /// 컴파일러가 합과 겹칠 수 있다고 보고 하나씩 더한다.
    #[inline(always)]
    fn add_all(&mut self, combos: &[Arrival], reaches: &[[f64; N]]) {
        for combo in combos {
            let reach = reaches[usize::from(combo.index)];
            let plus_reach = |sum: [f64; N]| std::array::from_fn(|n| sum[n] + reach[n]);
            self.total = plus_reach(self.total);
            for card in combo.cards {
                let sum = &mut self.by_card[usize::from(card & 63)];
                *sum = plus_reach(*sum);
            }
        }
    }

    /// `cards` 중 하나라도 쓰는 콤보를 뺀 합.
    #[inline(always)]
    fn without_blocked(&self, cards: [u8; 2]) -> [f64; N] {
        let [low, high] = cards.map(|card| &self.by_card[usize::from(card & 63)]);
        std::array::from_fn(|n| self.total[n] - low[n] - high[n])
    }
}
