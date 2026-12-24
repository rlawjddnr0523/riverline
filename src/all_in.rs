//! 핸드 클래스끼리의 올인 승률표.
//!
//! 두 플레이어가 프리플랍에서 올인하면 남은 것은 보드 5장뿐이라, 클래스 쌍마다 가능한 콤보 쌍과
//! 보드를 모두 센 값이 정확한 에퀴티다. 값은 승과 무승부의 개수를 정수로 둔다.
//!
//! 표는 `data/all_in_equity.bin`에 담겨 실행 파일에 함께 들어간다. 다시 만들려면
//! `cargo run --release --example all_in_table`.
//!
//! 파일은 `a`, `b` 순(각각 핸드 클래스 인덱스)의 169×169칸이고, 칸마다 `a`의 승 수와 무승부
//! 수를 리틀 엔디언 `u32` 두 개로 적는다. 콤보 쌍의 수는 읽을 때 다시 센다.
//!
//! # 계산
//!
//! 보드를 바깥 루프로 둔다. 클래스 단위의 합은 수트를 바꿔도 같으므로, 수트만 다른 보드는
//! 하나만 세고 묶인 보드 수를 곱한다. 보드마다 콤보를 한 번씩만 평가해 핸드 랭크 순으로 놓고,
//! 약한 것부터 지나가며 앞에 쌓인 클래스별 콤보 수를 승 수에 더한다.

use std::sync::LazyLock;

use rayon::ThreadPoolBuilder;
use rayon::prelude::*;

use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::evaluator::{HandRank, evaluate};
use crate::hand_class::HandClass;

const CLASSES: usize = HandClass::COUNT;
/// 콤보 쌍 하나에 깔릴 수 있는 보드의 수. 남은 48장에서 5장을 고른다.
const BOARDS_PER_COMBO_PAIR: u64 = 1_712_304;
/// 파일에서 칸 하나의 바이트 수.
const ENTRY: usize = 8;

const TABLE: &[u8] = include_bytes!("../data/all_in_equity.bin");
const _: () = assert!(TABLE.len() == CLASSES * CLASSES * ENTRY);

/// 클래스 쌍마다 카드가 겹치지 않는 콤보 쌍의 수.
static COMBO_PAIRS: LazyLock<Vec<u32>> = LazyLock::new(|| {
    let combos: Vec<Vec<Combo>> = HandClass::all()
        .map(|class| class.combos().collect())
        .collect();
    combos
        .iter()
        .flat_map(|a| combos.iter().map(move |b| disjoint_pairs(a, b)))
        .collect()
});

pub(crate) fn disjoint_pairs(a: &[Combo], b: &[Combo]) -> u32 {
    let mut count = 0;
    for &x in a {
        let cards: CardSet = x.cards().into_iter().collect();
        count += b.iter().filter(|y| !y.overlaps(cards)).count() as u32;
    }
    count
}

/// 핸드 클래스 `a`가 `b`를 상대로 올인했을 때의 결과. 개수는 모두 (콤보 쌍, 보드) 단위다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AllInMatchup {
    /// 카드가 겹치지 않는 (`a`의 콤보, `b`의 콤보) 쌍의 수.
    pub combo_pairs: u32,
    /// `a`가 이기는 수.
    pub wins: u32,
    /// 비기는 수.
    pub ties: u32,
}

impl AllInMatchup {
    /// 센 전체 수. 콤보 쌍마다 보드 1,712,304개다. 여기서 `wins`와 `ties`를 빼면 `a`가 지는 수다.
    pub fn total(self) -> u64 {
        u64::from(self.combo_pairs) * BOARDS_PER_COMBO_PAIR
    }

    /// `a`의 에퀴티(0~1). 무승부는 절반이다.
    pub fn equity(self) -> f64 {
        // 분자와 분모가 모두 f64로 정확히 옮겨지는 정수라 반올림은 나눗셈 한 번뿐이다.
        (2 * u64::from(self.wins) + u64::from(self.ties)) as f64 / (2 * self.total()) as f64
    }
}

/// 저장된 표에서 `a` 대 `b`의 결과를 읽는다.
pub fn all_in_matchup(a: HandClass, b: HandClass) -> AllInMatchup {
    let cell = a.index() * CLASSES + b.index();
    let entry = &TABLE[cell * ENTRY..][..ENTRY];
    let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().expect("4바이트다"));
    AllInMatchup {
        combo_pairs: COMBO_PAIRS[cell],
        wins: number(0),
        ties: number(4),
    }
}

/// 표를 처음부터 계산해 `data/all_in_equity.bin`의 내용을 만든다. `threads`가 0이면 코어 수만큼
/// 쓴다. 결과는 스레드 수와 무관하다.
pub fn compute_all_in_table(threads: usize) -> Vec<u8> {
    count_boards(&canonical_boards(), threads).to_bytes()
}

/// 수트만 다른 보드를 묶은 대표 보드와 묶인 보드 수.
fn canonical_boards() -> Vec<(CardSet, u32)> {
    canonical_boards_of(5)
}

/// 카드 `size`장짜리 대표 보드와 묶인 보드 수.
pub(crate) fn canonical_boards_of(size: usize) -> Vec<(CardSet, u32)> {
    let mut boards = Vec::new();
    push_canonical_boards(0, CardSet::default(), size, &mut boards);
    boards
}

fn push_canonical_boards(
    start: usize,
    board: CardSet,
    left: usize,
    boards: &mut Vec<(CardSet, u32)>,
) {
    if left == 0 {
        // 수트 순열은 수트별 랭크 마스크의 순서만 바꾼다. 마스크가 큰 것부터 놓인 보드가 대표다.
        let masks = [0, 1, 2, 3].map(|suit| board.suit_ranks(suit));
        if masks.is_sorted_by(|a, b| a >= b) {
            // 묶인 보드 수는 마스크 네 개를 늘어놓는 서로 다른 방법의 수다.
            let repeats: u32 = masks
                .chunk_by(|a, b| a == b)
                .map(|same| (1..=same.len() as u32).product::<u32>())
                .product();
            boards.push((board, 24 / repeats));
        }
        return;
    }
    for index in start..=52 - left {
        let mut next = board;
        next.insert(Card::from_index(index).expect("52 미만이다"));
        push_canonical_boards(index + 1, next, left - 1, boards);
    }
}

/// 계산에 쓰는 콤보 하나.
pub(crate) struct Entry {
    set: CardSet,
    cards: [usize; 2],
    class: usize,
}

/// 클래스 쌍마다의 승 수와 무승부 수.
///
/// 칸 하나는 많아야 144 콤보 쌍 × 1,712,304 보드 = 246,571,776이라 `u32`에 들어간다.
pub(crate) struct Tally {
    pub(crate) wins: Vec<u32>,
    pub(crate) ties: Vec<u32>,
}

impl Tally {
    pub(crate) fn new() -> Tally {
        Tally {
            wins: vec![0; CLASSES * CLASSES],
            ties: vec![0; CLASSES * CLASSES],
        }
    }

    /// 보드 하나를 `weight`번 센다. `live`는 다시 쓰는 작업 공간이다.
    pub(crate) fn add_board(
        &mut self,
        entries: &[Entry],
        board: CardSet,
        weight: u32,
        live: &mut Vec<(HandRank, u16)>,
    ) {
        live.clear();
        for (index, entry) in entries.iter().enumerate() {
            let [a, b] = entry
                .cards
                .map(|card| Card::from_index(card).expect("52 미만이다"));
            if board.contains(a) || board.contains(b) {
                continue;
            }
            let mut seven = board;
            seven.insert(a);
            seven.insert(b);
            live.push((evaluate(seven), index as u16));
        }
        live.sort_unstable();

        // 지금까지 지나온(핸드 랭크가 더 낮은) 콤보의 클래스별 수. 미리 `weight`를 곱해 둔다.
        let mut below = [0u32; CLASSES];
        // 그중 카드마다 그 카드를 든 콤보의 클래스. 카드를 나눠 가진 쌍을 다시 빼는 데 쓴다.
        let mut below_with = [[0u8; 46]; 52];
        let mut count_with = [0usize; 52];

        for group in live.chunk_by(|a, b| a.0 == b.0) {
            for &(_, index) in group {
                let x = &entries[usize::from(index)];
                let row = x.class * CLASSES;
                let wins = &mut self.wins[row..row + CLASSES];
                for (wins, below) in wins.iter_mut().zip(&below) {
                    *wins += below;
                }
                for card in x.cards {
                    for &class in &below_with[card][..count_with[card]] {
                        wins[usize::from(class)] -= weight;
                    }
                }
                let ties = &mut self.ties[row..row + CLASSES];
                for &(_, other) in group {
                    let y = &entries[usize::from(other)];
                    if y.cards
                        .iter()
                        .all(|&card| !x.set.contains(Card::from_index(card).expect("52 미만이다")))
                    {
                        ties[y.class] += weight;
                    }
                }
            }
            for &(_, index) in group {
                let entry = &entries[usize::from(index)];
                below[entry.class] += weight;
                for card in entry.cards {
                    below_with[card][count_with[card]] = entry.class as u8;
                    count_with[card] += 1;
                }
            }
        }
    }

    fn merge(mut self, other: Tally) -> Tally {
        for (a, b) in self.wins.iter_mut().zip(other.wins) {
            *a += b;
        }
        for (a, b) in self.ties.iter_mut().zip(other.ties) {
            *a += b;
        }
        self
    }

    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        self.wins
            .iter()
            .zip(&self.ties)
            .flat_map(|(wins, ties)| [wins.to_le_bytes(), ties.to_le_bytes()])
            .flatten()
            .collect()
    }
}

/// 콤보 인덱스 순의 모든 콤보.
pub(crate) fn entries() -> Vec<Entry> {
    (0..Combo::COUNT)
        .map(|index| {
            let combo = Combo::from_index(index).expect("콤보 수 미만이다");
            Entry {
                set: combo.cards().into_iter().collect(),
                cards: combo.cards().map(Card::index),
                class: HandClass::from(combo).index(),
            }
        })
        .collect()
}

/// 정수 합이라 보드를 어떻게 나눠 어떤 순서로 합쳐도 결과가 같다.
fn count_boards(boards: &[(CardSet, u32)], threads: usize) -> Tally {
    let entries = entries();
    let pool = ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("스레드 풀을 만들 수 있다");
    pool.install(|| {
        boards
            .par_chunks(1024)
            .fold(Tally::new, |mut tally, chunk| {
                let mut live = Vec::with_capacity(Combo::COUNT);
                for &(board, weight) in chunk {
                    tally.add_board(&entries, board, weight, &mut live);
                }
                tally
            })
            .reduce(Tally::new, Tally::merge)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_boards_stand_for_every_board_once() {
        let boards = canonical_boards();
        assert_eq!(boards.len(), 134_459);
        let total: u64 = boards.iter().map(|&(_, weight)| u64::from(weight)).sum();
        assert_eq!(total, 2_598_960);
    }

    #[test]
    fn counts_do_not_depend_on_the_number_of_threads() {
        // 여러 덩어리로 나뉘도록 대표 보드를 고루 뽑는다.
        let boards: Vec<_> = canonical_boards().into_iter().step_by(40).collect();
        let one = count_boards(&boards, 1).to_bytes();
        for threads in [3, 8] {
            assert!(
                count_boards(&boards, threads).to_bytes() == one,
                "{threads}"
            );
        }
    }
}
