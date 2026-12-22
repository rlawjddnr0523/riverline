//! 고정된 리버 보드에서 상대 콤보의 도달 확률을 콤보별로 합산한다.

use crate::card::CardSet;
use crate::combo::Combo;
use crate::evaluator::{HandRank, evaluate};
use crate::values::ComboValues;

struct RankedCombo {
    index: usize,
    /// 두 홀카드의 카드 인덱스.
    cards: [usize; 2],
    rank: HandRank,
}

/// 리버 보드와 겹치지 않는 콤보를 핸드 랭크가 약한 순으로 정렬해 둔 것.
pub(crate) struct RiverBoard {
    ranked: Vec<RankedCombo>,
}

impl RiverBoard {
    pub(crate) fn new(board: CardSet) -> RiverBoard {
        let mut ranked: Vec<RankedCombo> = (0..Combo::COUNT)
            .filter_map(Combo::from_index)
            .filter(|combo| !combo.overlaps(board))
            .map(|combo| {
                let mut cards = board;
                for card in combo.cards() {
                    cards.insert(card);
                }
                RankedCombo {
                    index: combo.index(),
                    cards: combo.cards().map(|card| card.index()),
                    rank: evaluate(cards),
                }
            })
            .collect();
        ranked.sort_by_key(|combo| combo.rank);
        RiverBoard { ranked }
    }

    /// 콤보마다, 겹치는 카드가 없는 상대 콤보의 도달 확률 합을 구한다.
    pub(crate) fn compatible_reach(&self, opponent_reach: &ComboValues, out: &mut ComboValues) {
        let mut sum = ReachSum::new();
        for combo in &self.ranked {
            sum.add(combo, opponent_reach);
        }
        out.fill(0.0);
        for combo in &self.ranked {
            // 자기 자신과 같은 콤보는 두 카드 모두에서 빠졌으므로 한 번 되돌린다.
            out[combo.index] = sum.without_blocked(combo) + opponent_reach[combo.index];
        }
    }

    /// 콤보마다, 이기는 상대 콤보의 도달 확률 합에서 지는 쪽의 합을 뺀 값을 구한다.
    pub(crate) fn showdown(&self, opponent_reach: &ComboValues, out: &mut ComboValues) {
        out.fill(0.0);
        // 핸드 랭크가 같은 묶음끼리는 무승부라서 묶음 단위로 누적한다.
        let ties = || self.ranked.chunk_by(|a, b| a.rank == b.rank);
        add_beaten_reach(ties(), 1.0, opponent_reach, out);
        add_beaten_reach(ties().rev(), -1.0, opponent_reach, out);
    }
}

/// 앞선 묶음들에 있는 상대 콤보의 도달 확률 합을 `sign`을 곱해 더한다.
fn add_beaten_reach<'a>(
    groups: impl Iterator<Item = &'a [RankedCombo]>,
    sign: f64,
    opponent_reach: &ComboValues,
    out: &mut ComboValues,
) {
    let mut sum = ReachSum::new();
    for group in groups {
        for combo in group {
            // 같은 콤보는 같은 묶음이라 아직 더해지지 않았으므로 되돌릴 것이 없다.
            out[combo.index] += sign * sum.without_blocked(combo);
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

    fn add(&mut self, combo: &RankedCombo, reach: &ComboValues) {
        let reach = reach[combo.index];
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
