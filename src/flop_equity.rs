//! 플랍마다의 핸드 클래스끼리의 승률.
//!
//! 플랍 하나를 정하면 남은 것은 턴과 리버뿐이라, 모두 깔아 센 값이 그 플랍에서의 정확한
//! 에퀴티다. 대표 플랍을 고르는 데 쓴다.
//!
//! # 계산
//!
//! [`crate::all_in`]의 표와 같이 보드를 바깥 루프로 두고 콤보를 핸드 랭크 순으로 누적한다.
//! 클래스 단위의 합은 수트를 바꿔도 같으므로, 플랍을 그대로 두는 수트 바꾸기로 서로 옮겨지는
//! 턴·리버는 하나만 세고 묶인 수를 곱한다. 같은 이유로 수트만 다른 플랍은 대표 하나만 센다.

use rayon::ThreadPoolBuilder;
use rayon::prelude::*;

use crate::all_in::{Entry, Tally, canonical_boards_of, disjoint_pairs, entries};
use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::hand_class::HandClass;

const CLASSES: usize = HandClass::COUNT;
const CELLS: usize = CLASSES * CLASSES;
/// 콤보 쌍 하나에 깔릴 수 있는 턴·리버의 수. 남은 45장에서 2장을 고른다.
const RUNOUTS_PER_COMBO_PAIR: u32 = 990;
/// [`FlopEquities::to_bytes`]에서 플랍 하나의 바이트 수.
const BYTES_PER_FLOP: usize = CELLS * 8;

/// 수트만 다른 플랍을 묶은 대표 플랍 1,755가지와 묶인 플랍 수. 묶인 수의 합은 22,100이다.
/// 카드는 랭크가 높은 것부터 놓는다.
pub fn canonical_flops() -> Vec<([Card; 3], u32)> {
    canonical_boards_of(3)
        .into_iter()
        .map(|(board, count)| {
            let mut cards = (0..52)
                .rev()
                .filter_map(Card::from_index)
                .filter(|&card| board.contains(card));
            let flop = [(); 3].map(|()| cards.next().expect("카드가 3장이다"));
            (flop, count)
        })
        .collect()
}

/// 한 플랍에서 핸드 클래스 `a`가 `b`를 상대로 올인했을 때의 결과. 개수는 모두
/// (콤보 쌍, 턴·리버) 단위다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FlopMatchup {
    /// 서로도 플랍과도 카드가 겹치지 않는 (`a`의 콤보, `b`의 콤보) 쌍의 수.
    pub combo_pairs: u32,
    /// `a`가 이기는 수.
    pub wins: u32,
    /// 비기는 수.
    pub ties: u32,
}

impl FlopMatchup {
    /// 센 전체 수. 콤보 쌍마다 턴·리버 990가지다.
    pub fn total(self) -> u64 {
        u64::from(self.combo_pairs) * u64::from(RUNOUTS_PER_COMBO_PAIR)
    }
}

/// 플랍 하나에서 센 값.
struct Counts {
    tally: Tally,
    combo_pairs: Vec<u32>,
}

/// 플랍 여러 개의 클래스별 승·무 수.
pub struct FlopEquities {
    flops: Vec<([Card; 3], u32)>,
    counts: Vec<Counts>,
}

impl FlopEquities {
    /// `flops`(플랍과 묶인 플랍 수)를 모두 센다. `threads`가 0이면 코어 수만큼 쓴다. 결과는
    /// 스레드 수와 무관하다. 플랍 하나에 228KB를 쓴다.
    pub fn compute(flops: &[([Card; 3], u32)], threads: usize) -> FlopEquities {
        let entries = entries();
        let pool = ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("스레드 풀을 만들 수 있다");
        let counts = pool.install(|| {
            flops
                .par_iter()
                .map(|&(flop, _)| Counts {
                    tally: count_flop(&entries, flop),
                    combo_pairs: combo_pairs(flop),
                })
                .collect()
        });
        FlopEquities {
            flops: flops.to_vec(),
            counts,
        }
    }

    /// 센 플랍과 묶인 플랍 수.
    pub fn flops(&self) -> &[([Card; 3], u32)] {
        &self.flops
    }

    /// `flops()[flop]`에서 `a` 대 `b`의 결과.
    pub fn matchup(&self, flop: usize, a: HandClass, b: HandClass) -> FlopMatchup {
        self.cell(flop, a.index() * CLASSES + b.index())
    }

    pub(crate) fn cell(&self, flop: usize, cell: usize) -> FlopMatchup {
        let counts = &self.counts[flop];
        FlopMatchup {
            combo_pairs: counts.combo_pairs[cell],
            wins: counts.tally.wins[cell],
            ties: counts.tally.ties[cell],
        }
    }

    /// 다시 세지 않도록 승·무 수를 적는다. 플랍 순서대로 `a`, `b` 순의 169×169칸이고, 칸마다
    /// 승 수와 무승부 수를 리틀 엔디언 `u32` 두 개로 둔다.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.counts
            .iter()
            .flat_map(|counts| counts.tally.to_bytes())
            .collect()
    }

    /// [`to_bytes`](Self::to_bytes)를 읽는다. `flops`는 셀 때와 같아야 한다. 길이가 맞지 않으면
    /// `None`이다.
    pub fn from_bytes(flops: &[([Card; 3], u32)], bytes: &[u8]) -> Option<FlopEquities> {
        if bytes.len() != flops.len() * BYTES_PER_FLOP {
            return None;
        }
        let counts = flops
            .par_iter()
            .zip(bytes.par_chunks(BYTES_PER_FLOP))
            .map(|(&(flop, _), chunk)| {
                let mut tally = Tally::new();
                for (cell, entry) in chunk.as_chunks::<8>().0.iter().enumerate() {
                    let (wins, ties) = entry.split_at(4);
                    tally.wins[cell] = u32::from_le_bytes(wins.try_into().expect("4바이트다"));
                    tally.ties[cell] = u32::from_le_bytes(ties.try_into().expect("4바이트다"));
                }
                Counts {
                    tally,
                    combo_pairs: combo_pairs(flop),
                }
            })
            .collect();
        Some(FlopEquities {
            flops: flops.to_vec(),
            counts,
        })
    }
}

/// 클래스 쌍마다 서로도 플랍과도 겹치지 않는 콤보 쌍의 수.
fn combo_pairs(flop: [Card; 3]) -> Vec<u32> {
    let dead: CardSet = flop.into_iter().collect();
    let combos: Vec<Vec<Combo>> = HandClass::all()
        .map(|class| class.combos().filter(|c| !c.overlaps(dead)).collect())
        .collect();
    combos
        .iter()
        .flat_map(|a| combos.iter().map(move |b| disjoint_pairs(a, b)))
        .collect()
}

/// 플랍에 턴·리버를 모두 깔아 센다.
fn count_flop(entries: &[Entry], flop: [Card; 3]) -> Tally {
    let mut tally = Tally::new();
    let mut live = Vec::with_capacity(Combo::COUNT);
    for (board, weight) in runouts(flop) {
        tally.add_board(entries, board, weight, &mut live);
    }
    tally
}

/// 턴·리버까지 깔린 보드 중 대표와 묶인 수. 묶인 수의 합은 남은 49장에서 2장을 고르는 1,176이다.
fn runouts(flop: [Card; 3]) -> Vec<(CardSet, u32)> {
    let dead: CardSet = flop.into_iter().collect();
    // 플랍을 그대로 두는 수트 바꾸기. 항상 제자리 바꾸기가 들어 있다.
    let kept: Vec<[usize; 4]> = suit_permutations()
        .into_iter()
        .filter(|suits| flop.iter().all(|&card| dead.contains(swap(card, suits))))
        .collect();
    let rest: Vec<Card> = (0..52)
        .filter_map(Card::from_index)
        .filter(|&card| !dead.contains(card))
        .collect();

    let mut boards = Vec::new();
    for (at, &turn) in rest.iter().enumerate() {
        for &river in &rest[at + 1..] {
            let pair = [turn.index(), river.index()];
            let mut images: Vec<[usize; 2]> = kept
                .iter()
                .map(|suits| {
                    let mut image = [turn, river].map(|card| swap(card, suits).index());
                    image.sort_unstable();
                    image
                })
                .collect();
            images.sort_unstable();
            // 옮겨지는 것 중 가장 앞선 것이 대표다.
            if images[0] != pair {
                continue;
            }
            images.dedup();
            let mut board = dead;
            board.insert(turn);
            board.insert(river);
            boards.push((board, images.len() as u32));
        }
    }
    boards
}

fn swap(card: Card, suits: &[usize; 4]) -> Card {
    let index = usize::from(card.rank()) * 4 + suits[usize::from(card.suit())];
    Card::from_index(index).expect("52 미만이다")
}

fn suit_permutations() -> Vec<[usize; 4]> {
    (0..256)
        .map(|code| [0, 1, 2, 3].map(|at| (code >> (2 * at)) & 3))
        .filter(|suits| (0..4).all(|suit| suits.contains(&suit)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runouts_stand_for_every_turn_and_river_once() {
        for (flop, _) in canonical_flops() {
            let total: u32 = runouts(flop).iter().map(|&(_, weight)| weight).sum();
            assert_eq!(total, 1_176, "{flop:?}");
        }
    }
}
