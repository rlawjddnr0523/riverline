//! 보드마다 상대 콤보의 도달 확률을 콤보별로 합산한다.

use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::evaluator::{HandRank, evaluate};
use crate::symmetry::{Deal, Runouts};
use crate::values::{add_deals, reach_after_deal, scratch};

struct RankedCombo {
    /// 값 배열의 칸 번호.
    slot: usize,
    /// 두 홀카드의 카드 인덱스.
    cards: [usize; 2],
    /// 리버 보드에서만 있다.
    rank: Option<HandRank>,
}

/// 두 레인지의 합집합 중 보드와 겹치지 않는 콤보. 리버 보드면 핸드 랭크가 약한 순으로 정렬해 둔다.
pub(crate) struct Board {
    combos: Vec<RankedCombo>,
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
    /// `board`는 3장(플랍), 4장(턴) 또는 5장(리버)이다. `union`은 값 배열의 칸 순서로 적은
    /// 콤보들이다([`Layout::union`](crate::tree::Layout::union)). `runouts`는 `board`에서 앞으로
    /// 깔릴 카드의 구성이다.
    pub(crate) fn new(board: CardSet, union: &[Combo], runouts: &Runouts) -> Board {
        let is_river = board.len() == 5;
        // 보드 수천 개를 만들기 때문에 남는 용량 없이 한 번에 잡는다.
        let playable = union.iter().filter(|combo| !combo.overlaps(board)).count();
        let mut combos = Vec::with_capacity(playable);
        let ranked = union
            .iter()
            .enumerate()
            .filter(|(_, combo)| !combo.overlaps(board))
            .map(|(slot, &combo)| {
                let mut cards = board;
                for card in combo.cards() {
                    cards.insert(card);
                }
                RankedCombo {
                    slot,
                    cards: combo.cards().map(|card| card.index()),
                    rank: is_river.then(|| evaluate(cards)),
                }
            });
        combos.extend(ranked);
        combos.sort_by_key(|combo| combo.rank);
        Board {
            combos,
            runouts: runouts
                .computed
                .iter()
                .map(|(card, after)| {
                    let mut next = board;
                    next.insert(*card);
                    Board::new(next, union, after)
                })
                .collect(),
            deals: runouts.deals.clone(),
        }
    }

    /// 같은 인자로 [`Board::new`]를 만들 때 차지하는 바이트 수. 수트를 바꾸는 표는 몇백 KB라 뺀다.
    pub(crate) fn memory_bytes(board: CardSet, union: &[Combo], runouts: &Runouts) -> u64 {
        let playable = union.iter().filter(|combo| !combo.overlaps(board)).count();
        let own = size_of::<Board>()
            + playable * size_of::<RankedCombo>()
            + runouts.deals.len() * size_of::<Deal>();
        let below: u64 = runouts
            .computed
            .iter()
            .map(|(card, after)| {
                let mut next = board;
                next.insert(*card);
                Board::memory_bytes(next, union, after)
            })
            .sum();
        own as u64 + below
    }

    pub(crate) fn runouts(&self) -> &[Board] {
        &self.runouts
    }

    pub(crate) fn deals(&self) -> &[Deal] {
        &self.deals
    }

    /// 더 벳하지 않고 남은 카드를 모두 깔아 쇼다운한다고 할 때의 [`Board::showdown`] 값.
    pub(crate) fn showdown_over_runouts(&self, opponent_reach: &[f64], out: &mut [f64]) {
        if self.runouts.is_empty() {
            return self.showdown(opponent_reach, out);
        }
        let mut reach = scratch(out.len());
        reach_after_deal(opponent_reach, self.deals.len(), &mut reach);
        let mut values = scratch(self.runouts.len() * out.len());
        for (runout, values) in self.runouts.iter().zip(values.chunks_exact_mut(out.len())) {
            runout.showdown_over_runouts(&reach, values);
        }
        add_deals(&values, &self.deals, out);
    }

    /// 콤보마다, 겹치는 카드가 없는 상대 콤보의 도달 확률 합을 구한다.
    pub(crate) fn compatible_reach(&self, opponent_reach: &[f64], out: &mut [f64]) {
        let mut sum = ReachSum::new();
        for combo in &self.combos {
            sum.add(combo, opponent_reach);
        }
        out.fill(0.0);
        for combo in &self.combos {
            // 자기 자신과 같은 콤보는 두 카드 모두에서 빠졌으므로 한 번 되돌린다.
            out[combo.slot] = sum.without_blocked(combo) + opponent_reach[combo.slot];
        }
    }

    /// 콤보마다, 이기는 상대 콤보의 도달 확률 합에서 지는 쪽의 합을 뺀 값을 구한다.
    /// 리버 보드에서만 부른다.
    pub(crate) fn showdown(&self, opponent_reach: &[f64], out: &mut [f64]) {
        debug_assert!(self.runouts.is_empty(), "쇼다운은 리버에서만 한다");
        out.fill(0.0);
        // 핸드 랭크가 같은 묶음끼리는 무승부라서 묶음 단위로 누적한다.
        let ties = || self.combos.chunk_by(|a, b| a.rank == b.rank);
        add_beaten_reach(ties(), 1.0, opponent_reach, out);
        add_beaten_reach(ties().rev(), -1.0, opponent_reach, out);
    }
}

/// 앞선 묶음들에 있는 상대 콤보의 도달 확률 합을 `sign`을 곱해 더한다.
fn add_beaten_reach<'a>(
    groups: impl Iterator<Item = &'a [RankedCombo]>,
    sign: f64,
    opponent_reach: &[f64],
    out: &mut [f64],
) {
    let mut sum = ReachSum::new();
    for group in groups {
        for combo in group {
            // 같은 콤보는 같은 묶음이라 아직 더해지지 않았으므로 되돌릴 것이 없다.
            out[combo.slot] += sign * sum.without_blocked(combo);
        }
        for combo in group {
            sum.add(combo, opponent_reach);
        }
    }
}

/// 상대 콤보의 도달 확률 누적합. 블로커 보정을 위해 카드별 합도 함께 센다.
struct ReachSum {
    total: f64,
    by_card: [f64; 52],
}

impl ReachSum {
    fn new() -> ReachSum {
        ReachSum {
            total: 0.0,
            by_card: [0.0; 52],
        }
    }

    fn add(&mut self, combo: &RankedCombo, reach: &[f64]) {
        let reach = reach[combo.slot];
        self.total += reach;
        for card in combo.cards {
            self.by_card[card] += reach;
        }
    }

    /// `combo`의 두 카드 중 하나라도 쓰는 콤보를 뺀 합.
    fn without_blocked(&self, combo: &RankedCombo) -> f64 {
        self.total - self.by_card[combo.cards[0]] - self.by_card[combo.cards[1]]
    }
}
