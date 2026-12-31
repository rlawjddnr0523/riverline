//! 세 명이 프리플랍에서 올인했을 때의 승률표.
//!
//! 클래스 셋마다 가능한 콤보 셋과 보드를 모두 센 정확한 값이다. 이기면 팟 전부, 둘이 비기면 절반, 셋이
//! 비기면 3분의 1을 얻으므로, 몫을 6분의 1 단위로 세면 언제나 정수다.
//!
//! 표가 19MB라 실행 파일에 넣지 않는다. 한 번 계산해 파일로 두고 쓴다(예제 `three_way_table`).
//!
//! # 계산
//!
//! 두 명의 표(`all_in`)처럼 보드를 바깥 루프로 두고, 보드마다 콤보를 한 번씩만 평가해 약한 것부터
//! 지나간다. 콤보 하나가 클래스마다 이기는 콤보를 `w`개, 비기는 콤보를 `t`개라고 하면, 두 상대의 클래스가
//! `b`와 `c`일 때 얻는 몫의 합은 `6 w[b] w[c] + 3 w[b] t[c] + 3 t[b] w[c] + 2 t[b] t[c]`다.
//!
//! 여기에는 두 상대가 같은 카드를 든, 있을 수 없는 짝도 들어 있다. 카드마다 그 카드를 든 콤보만으로 같은
//! 합을 구해 뺀다. 두 상대의 콤보가 똑같으면 카드 두 장에서 한 번씩 두 번 빠지므로 한 번 되돌린다.

use std::array;
use std::sync::{LazyLock, Mutex};

use rayon::ThreadPoolBuilder;
use rayon::prelude::*;

use crate::all_in::canonical_boards_of;
use crate::card::{Card, CardSet, RANKS};
use crate::combo::Combo;
use crate::evaluator::{HandRank, evaluate};
use crate::hand_class::HandClass;

const CLASSES: usize = HandClass::COUNT;
/// 순서를 따지지 않는 두 상대의 클래스 짝의 수.
const PAIRS: usize = CLASSES * (CLASSES + 1) / 2;
/// 콤보 셋에 깔릴 수 있는 보드의 수. 남은 46장에서 5장을 고른다.
const BOARDS_PER_COMBO_TRIPLE: u64 = 1_370_754;
/// 카드 한 장과 함께 들 수 있는 카드의 종류. 무늬가 같은 랭크 13칸 다음에 무늬가 다른 랭크 13칸이다.
const PARTNERS: usize = 2 * RANKS.len();
/// 한 번에 세는 대표 보드의 수. 칸 하나는 보드마다 많아야 콤보 셋 1,728개 × 6 × 묶인 보드 24개 =
/// 248,832씩 늘어나므로, 17,260개까지는 `u32`에 들어간다.
const CHUNK: usize = 2_048;

/// 핸드 클래스 셋의 올인 승률표.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ThreeWayEquities {
    /// `a`마다 `b <= c`인 짝의 순서로, `a`가 얻는 몫의 합.
    sixths: Vec<u64>,
}

/// 핸드 클래스 `a`가 `b`, `c`와 셋이 올인했을 때의 결과. 모두 (콤보 셋, 보드) 단위로 센다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ThreeWayMatchup {
    /// 카드가 서로 겹치지 않는 (`a`의 콤보, `b`의 콤보, `c`의 콤보)의 수. `AA` 셋처럼 있을 수 없으면 0이다.
    pub combo_triples: u32,
    /// `a`가 얻는 몫의 합. 단위는 팟의 6분의 1이다.
    pub sixths: u64,
}

impl ThreeWayMatchup {
    /// 센 전체 수. 콤보 셋마다 보드 1,370,754개다.
    pub fn total(self) -> u64 {
        u64::from(self.combo_triples) * BOARDS_PER_COMBO_TRIPLE
    }

    /// `a`의 에퀴티(0~1). 있을 수 없는 셋이면 `None`이다.
    pub fn equity(self) -> Option<f64> {
        (self.combo_triples > 0).then(|| self.sixths as f64 / (6 * self.total()) as f64)
    }
}

impl ThreeWayEquities {
    /// 표를 처음부터 계산한다. `threads`가 0이면 코어 수만큼 쓴다. 결과는 스레드 수와 무관하다.
    pub fn compute(threads: usize) -> ThreeWayEquities {
        count_boards(&canonical_boards_of(5), threads)
    }

    pub fn matchup(&self, a: HandClass, b: HandClass, c: HandClass) -> ThreeWayMatchup {
        ThreeWayMatchup {
            combo_triples: disjoint_triples(a, b, c),
            sixths: self.sixths[a.index() * PAIRS + pair_index(b.index(), c.index())],
        }
    }

    /// [`ThreeWayMatchup::sixths`]만 읽는다. 셋의 비율만 쓸 때다.
    pub(crate) fn matchup_sixths(&self, a: HandClass, b: HandClass, c: HandClass) -> f64 {
        self.sixths[a.index() * PAIRS + pair_index(b.index(), c.index())] as f64
    }

    /// 파일로 둘 내용. 칸마다 리틀 엔디언 `u64`다.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.sixths.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    /// [`ThreeWayEquities::to_bytes`]의 내용을 읽는다. 길이가 다르면 `None`이다.
    pub fn from_bytes(bytes: &[u8]) -> Option<ThreeWayEquities> {
        let (numbers, rest) = bytes.as_chunks::<8>();
        (numbers.len() == CLASSES * PAIRS && rest.is_empty()).then(|| ThreeWayEquities {
            sixths: numbers.iter().map(|&n| u64::from_le_bytes(n)).collect(),
        })
    }
}

/// 짝 `(b, c)`의 순번. 순서는 따지지 않는다.
fn pair_index(b: usize, c: usize) -> usize {
    let (low, high) = (b.min(c), b.max(c));
    low * (2 * CLASSES - low + 1) / 2 + high - low
}

fn disjoint_triples(a: HandClass, b: HandClass, c: HandClass) -> u32 {
    let mut count = 0;
    for x in a.combos() {
        let mine: CardSet = x.cards().into_iter().collect();
        for y in b.combos().filter(|y| !y.overlaps(mine)) {
            let seen: CardSet = x.cards().into_iter().chain(y.cards()).collect();
            count += c.combos().filter(|z| !z.overlaps(seen)).count() as u32;
        }
    }
    count
}

/// 계산에 쓰는 콤보 하나.
struct Entry {
    cards: [usize; 2],
    class: usize,
}

/// 콤보 인덱스 순의 모든 콤보.
static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    (0..Combo::COUNT)
        .map(|index| {
            let combo = Combo::from_index(index).expect("콤보 수 미만이다");
            Entry {
                cards: combo.cards().map(Card::index),
                class: HandClass::from(combo).index(),
            }
        })
        .collect()
});

/// 랭크마다, 그 랭크의 카드가 함께 든 카드의 종류별로 만드는 클래스. 무늬가 같은 같은 랭크는 없는 종류라
/// 아무 클래스나 적는다. 그 칸은 언제나 0이다.
static CLASS_WITH: LazyLock<[[usize; PARTNERS]; RANKS.len()]> = LazyLock::new(|| {
    array::from_fn(|rank| {
        array::from_fn(|partner| {
            let (other, suited) = (partner % RANKS.len(), partner < RANKS.len());
            HandClass::from_ranks(rank.max(other), rank.min(other), suited).index()
        })
    })
});

/// 카드 `card`에게 `other`가 어떤 종류인지.
fn partner(card: usize, other: usize) -> usize {
    let suited = card % 4 == other % 4;
    other / 4 + if suited { 0 } else { RANKS.len() }
}

/// 콤보의 모임을 여러 갈래로 센 것.
struct Counts {
    classes: [u16; CLASSES],
    /// 카드마다, 그 카드를 든 콤보의 수를 함께 든 카드의 종류별로.
    with: [[u16; PARTNERS]; 52],
    /// 카드마다, 함께 든 카드들의 비트.
    mates: [u64; 52],
}

impl Counts {
    fn new() -> Counts {
        Counts {
            classes: [0; CLASSES],
            with: [[0; PARTNERS]; 52],
            mates: [0; 52],
        }
    }

    fn add(&mut self, x: &Entry) {
        self.classes[x.class] += 1;
        let [a, b] = x.cards;
        for (card, other) in [(a, b), (b, a)] {
            self.with[card][partner(card, other)] += 1;
            self.mates[card] |= 1 << other;
        }
    }

    fn remove(&mut self, x: &Entry) {
        self.classes[x.class] -= 1;
        let [a, b] = x.cards;
        for (card, other) in [(a, b), (b, a)] {
            self.with[card][partner(card, other)] -= 1;
            self.mates[card] &= !(1 << other);
        }
    }

    /// `x`와 카드가 겹치지 않는 콤보의 클래스별 수. `x` 자신은 모임에 없어야 한다.
    fn apart(&self, x: &Entry) -> [u16; CLASSES] {
        let mut classes = self.classes;
        for card in x.cards {
            for (&class, count) in CLASS_WITH[card / 4].iter().zip(self.with[card]) {
                classes[class] -= count;
            }
        }
        classes
    }

    /// `card`를 들고 `x`와 카드가 겹치지 않는 콤보의 수. 함께 든 카드의 종류별이다.
    fn apart_with(&self, card: usize, x: &Entry) -> [u16; PARTNERS] {
        let mut counts = self.with[card];
        for other in x.cards {
            counts[partner(card, other)] -= (self.mates[card] >> other & 1) as u16;
        }
        counts
    }
}

/// 콤보 하나가 상대 짝마다 얻는 몫의 합을 두 벡터의 곱으로 적은 것. 칸 `(b, c)`에서 `left[b] * right[c]`다.
struct Product<const N: usize> {
    left: [u16; N],
    right: [u16; N],
}

/// 종류마다 `wins`개를 이기고 `ties`개와 비길 때의 몫. 두 곱을 더하면 된다.
fn products<const N: usize>(wins: [u16; N], ties: [u16; N]) -> [Product<N>; 2] {
    [
        Product {
            left: array::from_fn(|kind| 6 * wins[kind] + 3 * ties[kind]),
            right: wins,
        },
        Product {
            left: array::from_fn(|kind| 3 * wins[kind] + 2 * ties[kind]),
            right: ties,
        },
    ]
}

/// `sums`의 모든 칸에 곱을 모두 더한 것의 `weight`배를 더한다.
///
/// 곱의 합은 콤보 하나마다 많아야 6 × 12 × 12이고 한 번에 콤보 열두 개까지 더하므로 `u16`에 들어간다.
/// 16비트로 모으면 한 번에 여덟 칸씩 더할 수 있다.
fn add_products<const N: usize>(sums: &mut [[u32; N]; N], products: &[Product<N>], weight: u32) {
    for (b, row) in sums.iter_mut().enumerate() {
        let mut found = [0u16; N];
        for product in products {
            let left = product.left[b];
            if left > 0 {
                for (found, right) in found.iter_mut().zip(&product.right) {
                    *found += left * right;
                }
            }
        }
        for (sum, found) in row.iter_mut().zip(found) {
            *sum += weight * u32::from(found);
        }
    }
}

/// 보드를 세면서 쌓는 합. 모두 팟의 6분의 1 단위이고, 바깥 차례는 `a`의 클래스다.
struct Tally {
    /// `[b][c]`. 두 상대의 카드가 겹치는 짝까지 센 것이다.
    all: Vec<[[u32; CLASSES]; CLASSES]>,
    /// `[랭크][i][j]`. 두 상대가 그 랭크의 카드 한 장을 똑같이 든 짝이다. `i`와 `j`는 두 상대가 함께 든
    /// 카드의 종류다.
    shared: Vec<[[[u32; PARTNERS]; PARTNERS]; RANKS.len()]>,
    /// `[b]`. 두 상대의 콤보가 똑같은 짝이다.
    same: Vec<[u32; CLASSES]>,
}

/// 보드마다 다시 쓰는 작업 공간.
struct Work {
    /// 보드와 겹치지 않는 콤보. 약한 것부터다.
    live: Vec<(HandRank, u16)>,
    /// `a`의 클래스마다 `Tally::all`에 더할 곱.
    products: Vec<Vec<Product<CLASSES>>>,
}

impl Tally {
    fn new() -> Tally {
        Tally {
            all: vec![[[0; CLASSES]; CLASSES]; CLASSES],
            shared: vec![[[[0; PARTNERS]; PARTNERS]; RANKS.len()]; CLASSES],
            same: vec![[0; CLASSES]; CLASSES],
        }
    }

    /// 보드 하나를 `weight`번 센다.
    fn add_board(&mut self, board: CardSet, weight: u32, work: &mut Work) {
        let Work {
            live,
            products: by_class,
        } = work;
        live.clear();
        for (index, entry) in ENTRIES.iter().enumerate() {
            let cards = entry
                .cards
                .map(|card| Card::from_index(card).expect("52 미만이다"));
            if cards.iter().any(|&card| board.contains(card)) {
                continue;
            }
            let mut seven = board;
            cards.into_iter().for_each(|card| seven.insert(card));
            live.push((evaluate(seven), index as u16));
        }
        live.sort_unstable();

        // 지금까지 지나온, 핸드 랭크가 더 낮은 콤보.
        let mut below = Counts::new();
        for group in live.chunk_by(|a, b| a.0 == b.0) {
            let group = || group.iter().map(|&(_, index)| &ENTRIES[usize::from(index)]);
            // 핸드 랭크가 같은 콤보.
            let mut level = Counts::new();
            group().for_each(|x| level.add(x));
            for x in group() {
                level.remove(x);
                let (wins, ties) = (below.apart(x), level.apart(x));
                for ((same, win), tie) in self.same[x.class].iter_mut().zip(wins).zip(ties) {
                    *same += weight * u32::from(6 * win + 2 * tie);
                }
                by_class[x.class].extend(products(wins, ties));
                self.add_shared(x, &below, &level, weight);
                level.add(x);
            }
            group().for_each(|x| below.add(x));
        }
        // 클래스마다 몰아서 더해야 같은 칸들을 거듭 읽고 쓰지 않는다.
        for (sums, products) in self.all.iter_mut().zip(by_class) {
            add_products(sums, products, weight);
            products.clear();
        }
    }

    /// 두 상대가 같은 카드 한 장을 든 짝을 카드마다 센다.
    fn add_shared(&mut self, x: &Entry, below: &Counts, level: &Counts, weight: u32) {
        for (rank, sums) in self.shared[x.class].iter_mut().enumerate() {
            for card in (4 * rank..4 * rank + 4).filter(|card| !x.cards.contains(card)) {
                if below.mates[card] | level.mates[card] != 0 {
                    let found = products(below.apart_with(card, x), level.apart_with(card, x));
                    add_products(sums, &found, weight);
                }
            }
        }
    }

    /// 겹치는 짝을 빼고 `sixths`에 더한다. 순서는 [`ThreeWayEquities`]와 같다.
    fn add_to(&self, sixths: &mut [u64]) {
        let parts = self.all.iter().zip(&self.shared).zip(&self.same);
        for (sixths, ((all, shared), same)) in
            sixths.as_chunks_mut::<PAIRS>().0.iter_mut().zip(parts)
        {
            for b in 0..CLASSES {
                for c in b..CLASSES {
                    sixths[pair_index(b, c)] += u64::from(all[b][c]);
                }
                sixths[pair_index(b, b)] += u64::from(same[b]);
            }
            for (classes, sums) in CLASS_WITH.iter().zip(shared) {
                for i in 0..PARTNERS {
                    for j in i..PARTNERS {
                        sixths[pair_index(classes[i], classes[j])] -= u64::from(sums[i][j]);
                    }
                }
            }
        }
    }
}

/// 정수 합이라 보드를 어떻게 나눠 어떤 순서로 합쳐도 결과가 같다.
fn count_boards(boards: &[(CardSet, u32)], threads: usize) -> ThreeWayEquities {
    let pool = ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("스레드 풀을 만들 수 있다");
    let sixths = Mutex::new(vec![0; CLASSES * PAIRS]);
    pool.install(|| {
        boards.par_chunks(CHUNK).for_each(|chunk| {
            let mut tally = Tally::new();
            let mut work = Work {
                live: Vec::with_capacity(Combo::COUNT),
                products: (0..CLASSES).map(|_| Vec::new()).collect(),
            };
            for &(board, weight) in chunk {
                tally.add_board(board, weight, &mut work);
            }
            tally.add_to(&mut sixths.lock().expect("더하다가 패닉하지 않는다"));
        });
    });
    ThreeWayEquities {
        sixths: sixths.into_inner().expect("더하다가 패닉하지 않는다"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::parse_cards;

    /// 정의대로 하나하나 센 것.
    fn count_one_by_one(board: CardSet) -> Vec<u64> {
        let live: Vec<_> = ENTRIES
            .iter()
            .filter(|x| {
                x.cards
                    .iter()
                    .all(|&card| !board.contains(Card::from_index(card).unwrap()))
            })
            .map(|x| {
                let cards = x.cards.map(|card| Card::from_index(card).unwrap());
                let mut seven = board;
                cards.into_iter().for_each(|card| seven.insert(card));
                let bits = x.cards.iter().fold(0u64, |bits, card| bits | 1 << card);
                (evaluate(seven), bits, x.class)
            })
            .collect();
        let mut sixths = vec![0; CLASSES * PAIRS];
        for &(mine, x, a) in &live {
            for (index, &(first, y, b)) in live.iter().enumerate() {
                if x & y != 0 || first > mine {
                    continue;
                }
                for &(second, z, c) in &live[index + 1..] {
                    if (x | y) & z != 0 || second > mine {
                        continue;
                    }
                    let share = match (first == mine, second == mine) {
                        (false, false) => 6,
                        (true, true) => 2,
                        _ => 3,
                    };
                    // 두 상대의 클래스가 같으면 서로 바꿔 앉은 것도 다른 셋이다.
                    let seats = if b == c { 2 } else { 1 };
                    sixths[a * PAIRS + pair_index(b, c)] += share * seats;
                }
            }
        }
        sixths
    }

    /// 평범한 보드, 모두 비기는 보드, 비기는 패가 많은 보드에서 모든 칸이 하나하나 센 것과 같다.
    #[test]
    fn every_cell_matches_a_direct_count() {
        ["Ks7d2c5h9s", "AsKsQsJsTs", "8s8h8d3c3s", "9h8h7h6d2h"]
            .par_iter()
            .for_each(|text| {
                let board: CardSet = parse_cards(text).unwrap().into_iter().collect();
                let counted = count_boards(&[(board, 1)], 1);
                assert!(counted.sixths == count_one_by_one(board), "{text}");
            });
    }

    #[test]
    fn a_weight_counts_the_board_that_many_times() {
        let boards = ["Ks7d2c5h9s", "8s8h8d3c3s"]
            .map(|text| parse_cards(text).unwrap().into_iter().collect::<CardSet>());
        let [first, second] = boards.map(|board| count_boards(&[(board, 1)], 1));
        let both = count_boards(&[(boards[0], 24), (boards[1], 5)], 1);
        for ((both, first), second) in both.sixths.iter().zip(first.sixths).zip(second.sixths) {
            assert_eq!(*both, 24 * first + 5 * second);
        }
        assert!(ThreeWayEquities::from_bytes(&both.to_bytes()).unwrap() == both);
        assert!(ThreeWayEquities::from_bytes(&both.to_bytes()[8..]).is_none());
    }

    #[test]
    fn pairs_are_numbered_without_gaps() {
        let mut next = 0;
        for b in 0..CLASSES {
            for c in b..CLASSES {
                assert_eq!((pair_index(b, c), pair_index(c, b)), (next, next));
                next += 1;
            }
        }
        assert_eq!(next, PAIRS);
    }
}
