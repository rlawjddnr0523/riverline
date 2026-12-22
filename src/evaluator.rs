//! 7장 핸드 랭크 평가기. 수트별 랭크 비트마스크만으로 계산하며 조회 테이블을 쓰지 않는다.

use crate::card::CardSet;

/// 족보. 뒤에 있을수록 강하다.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum HandCategory {
    HighCard,
    OnePair,
    TwoPair,
    Trips,
    Straight,
    Flush,
    FullHouse,
    Quads,
    StraightFlush,
}

/// 핸드 랭크. 값이 클수록 강하고, 같으면 무승부다.
///
/// 비트 구성은 `족보 << 26 | 주 랭크 마스크 << 13 | 키커 랭크 마스크`다.
/// 주 랭크는 족보를 이루는 카드, 키커는 남은 자리를 채우는 카드다.
/// 장수가 같은 랭크 마스크끼리는 정수 비교가 높은 카드부터 비교한 것과 같다.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct HandRank(u32);

impl HandRank {
    fn new(category: HandCategory, primary: u16, kickers: u16) -> HandRank {
        HandRank((category as u32) << 26 | (primary as u32) << 13 | kickers as u32)
    }

    pub fn category(self) -> HandCategory {
        use HandCategory::*;
        const ALL: [HandCategory; 9] = [
            HighCard,
            OnePair,
            TwoPair,
            Trips,
            Straight,
            Flush,
            FullHouse,
            Quads,
            StraightFlush,
        ];
        ALL[(self.0 >> 26) as usize]
    }
}

/// 마스크에서 높은 비트 `n`개만 남긴다.
fn top(mut mask: u16, n: u32) -> u16 {
    while mask.count_ones() > n {
        mask &= mask - 1;
    }
    mask
}

/// 스트레이트가 있으면 가장 높은 것의 최고 카드 비트를 돌려준다.
fn straight_high(ranks: u16) -> Option<u16> {
    // 한 칸 올리고 비트 0에 A를 복사해 A-2-3-4-5를 처리한다.
    let wheel = (ranks << 1) | (ranks >> 12);
    let runs = wheel & (wheel >> 1) & (wheel >> 2) & (wheel >> 3) & (wheel >> 4);
    // runs의 비트 i는 랭크 i-1부터 i+3까지의 5장이므로 최고 랭크는 i+3이다.
    (runs != 0).then(|| 1 << (runs.ilog2() + 3))
}

/// 홀카드와 보드를 합친 7장에서 가장 좋은 5장의 핸드 랭크를 구한다.
pub fn evaluate(cards: CardSet) -> HandRank {
    use HandCategory::*;
    debug_assert_eq!(cards.len(), 7);

    let [c, d, h, s] = [0, 1, 2, 3].map(|suit| cards.suit_ranks(suit));

    // 7장에서 플러시가 있으면 포카드와 풀하우스는 불가능하므로 바로 끝낸다.
    for suit in [c, d, h, s] {
        if suit.count_ones() >= 5 {
            return match straight_high(suit) {
                Some(high) => HandRank::new(StraightFlush, high, 0),
                None => HandRank::new(Flush, top(suit, 5), 0),
            };
        }
    }

    let ranks = c | d | h | s;
    let pairs = (c & d) | (c & h) | (c & s) | (d & h) | (d & s) | (h & s);
    let trips = (c & d & h) | (c & d & s) | (c & h & s) | (d & h & s);
    let quads = c & d & h & s;

    if quads != 0 {
        return HandRank::new(Quads, quads, top(ranks & !quads, 1));
    }
    if trips != 0 {
        let primary = top(trips, 1);
        let pair = top(pairs & !primary, 1);
        if pair != 0 {
            return HandRank::new(FullHouse, primary, pair);
        }
    }
    if let Some(high) = straight_high(ranks) {
        return HandRank::new(Straight, high, 0);
    }
    if trips != 0 {
        return HandRank::new(Trips, trips, top(ranks & !trips, 2));
    }
    if pairs.count_ones() >= 2 {
        let primary = top(pairs, 2);
        return HandRank::new(TwoPair, primary, top(ranks & !primary, 1));
    }
    if pairs != 0 {
        return HandRank::new(OnePair, pairs, top(ranks & !pairs, 3));
    }
    HandRank::new(HighCard, top(ranks, 5), 0)
}
