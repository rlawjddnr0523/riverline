//! 콤보(홀카드 두 장) 1,326개의 고정 인덱스.

use std::fmt;

use crate::card::{Card, CardSet};

/// 홀카드 두 장. 카드 인덱스가 `low < high`일 때 인덱스는 `high * (high - 1) / 2 + low`다.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Combo {
    low: Card,
    high: Card,
}

/// 높은 카드 인덱스가 `high`인 콤보가 시작하는 콤보 인덱스.
fn first_index_of(high: usize) -> usize {
    high * high.saturating_sub(1) / 2
}

impl Combo {
    pub const COUNT: usize = 52 * 51 / 2;

    /// 같은 카드 두 장이면 `None`.
    pub fn new(a: Card, b: Card) -> Option<Combo> {
        (a != b).then(|| Combo {
            low: a.min(b),
            high: a.max(b),
        })
    }

    pub fn from_index(index: usize) -> Option<Combo> {
        if index >= Combo::COUNT {
            return None;
        }
        let high = (1..52).take_while(|h| h * (h - 1) / 2 <= index).last()?;
        let low = index - high * (high - 1) / 2;
        Combo::new(Card::from_index(low)?, Card::from_index(high)?)
    }

    pub fn index(self) -> usize {
        let high = self.high.index();
        first_index_of(high) + self.low.index()
    }

    /// 낮은 카드, 높은 카드 순.
    pub fn cards(self) -> [Card; 2] {
        [self.low, self.high]
    }

    /// 보드 등 주어진 카드와 하나라도 겹치는지 판정한다.
    pub fn overlaps(self, cards: CardSet) -> bool {
        cards.contains(self.low) || cards.contains(self.high)
    }
}

/// 높은 카드부터 쓴다. 예: `AsKh`.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.high, self.low)
    }
}
