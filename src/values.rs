//! 콤보마다 값 하나를 담는 배열과 원소별 연산.
//!
//! 배열의 칸은 한 플레이어의 레인지에 든 콤보이고, 칸 번호는 [`Layout`](crate::tree::Layout)이
//! 정한다. 리버 안에서는 칸 순서 대신 [`Board`](crate::board::Board)의 보드 순서를 쓴다. 길이는
//! 스팟과 플레이어마다 다르다.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};

use rayon::prelude::*;

use crate::spot::Player;
use crate::symmetry::Deal;

thread_local! {
    /// 다 쓴 [`Scratch`]의 배열. 순회는 재귀라서 마지막에 반납한 것을 먼저 다시 꺼내면
    /// 배열마다 같은 깊이에서 쓰여, 필요한 크기로 한 번 자란 뒤에는 새로 잡지 않는다.
    static SPARE: RefCell<Vec<Vec<f64>>> = const { RefCell::new(Vec::new()) };
}

/// 잠깐 쓰고 버리는 배열. 스레드마다 모아 두고 다시 쓰므로 **내용이 정해져 있지 않다.**
/// 읽기 전에 모든 칸을 써야 한다.
///
/// 보관함은 꺼내고 넣을 때만 빌린다. 그래서 배열을 든 채로 재귀하거나 rayon 작업을 기다려도
/// 되고, 기다리는 동안 이 스레드가 받은 다른 작업은 다른 배열을 꺼내 간다.
pub(crate) struct Scratch {
    /// `len` 이상이다. 줄이지 않아야 다음에 늘릴 때 0으로 채우지 않는다.
    buffer: Vec<f64>,
    len: usize,
}

pub(crate) fn scratch(len: usize) -> Scratch {
    let mut buffer = SPARE.with_borrow_mut(Vec::pop).unwrap_or_default();
    if buffer.len() < len {
        buffer.resize(len, 0.0);
    }
    Scratch { buffer, len }
}

impl Deref for Scratch {
    type Target = [f64];

    fn deref(&self) -> &[f64] {
        &self.buffer[..self.len]
    }
}

impl DerefMut for Scratch {
    fn deref_mut(&mut self) -> &mut [f64] {
        &mut self.buffer[..self.len]
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let buffer = std::mem::take(&mut self.buffer);
        SPARE.with_borrow_mut(|spare| spare.push(buffer));
    }
}

pub(crate) fn zeros(len: usize) -> Vec<f64> {
    vec![0.0; len]
}

/// 원소별 곱을 `out`의 모든 칸에 쓴다.
pub(crate) fn product(a: &[f64], b: &[f64], out: &mut [f64]) {
    debug_assert_eq!(a.len(), out.len());
    debug_assert_eq!(b.len(), out.len());
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out = a * b;
    }
}

/// `out`에 `a`와 `b`의 원소별 곱을 더한다.
pub(crate) fn add_product(out: &mut [f64], a: &[f64], b: &[f64]) {
    debug_assert_eq!(a.len(), out.len());
    debug_assert_eq!(b.len(), out.len());
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out += a * b;
    }
}

pub(crate) fn add(out: &mut [f64], values: &[f64]) {
    debug_assert_eq!(out.len(), values.len());
    for (out, value) in out.iter_mut().zip(values) {
        *out += value;
    }
}

pub(crate) fn dot(a: &[f64], b: &[f64]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// 카드 `card_count`장 중 한 장이 깔리는 확률을 상대의 도달 확률에 곱한다.
///
/// 두 플레이어의 홀카드 네 장은 깔릴 수 없으므로 실제 후보는 `card_count - 4`장이다. 홀카드와
/// 겹치는 콤보는 다음 보드에서 빠지므로 도달 확률을 따로 지우지 않아도 된다. 결과는 `out`의
/// 모든 칸에 쓴다.
pub(crate) fn reach_after_deal(opponent_reach: &[f64], card_count: usize, out: &mut [f64]) {
    debug_assert_eq!(opponent_reach.len(), out.len());
    let share = 1.0 / (card_count - 4) as f64;
    for (out, reach) in out.iter_mut().zip(opponent_reach) {
        *out = reach * share;
    }
}

/// 대표 카드의 값을 병렬로 구한 뒤, 깔릴 수 있는 카드 전부의 `hero`의 값을 `out`에 합한다.
/// 더하는 순서는 카드 순서로 고정해서, 스레드 수나 실행 순서가 달라도 결과가 비트 단위로 같다.
///
/// `computed`는 대표 카드 순서다. `value`는 받은 배열의 모든 칸을 써야 한다. 들어 있는 값은
/// 정해져 있지 않다.
pub(crate) fn sum_in_parallel<T: Send>(
    computed: impl IndexedParallelIterator<Item = T>,
    value: impl Fn(T, &mut [f64]) + Sync,
    deals: &[Deal],
    hero: Player,
    out: &mut [f64],
) {
    let len = out.len();
    let mut per_computed = scratch(computed.len() * len);
    computed
        .zip(per_computed.par_chunks_exact_mut(len))
        .for_each(|(card, values)| value(card, values));
    add_deals(&per_computed, deals, hero, out);
}

/// 깔릴 수 있는 카드 전부의 `hero`의 값을 `out`에 합한다. `per_computed`는 대표 카드마다의 값을
/// 순서대로 이어 붙인 것이다. 대표가 아닌 카드의 값은 대표의 값을 콤보 칸을 바꿔 끼워 얻는다.
pub(crate) fn add_deals(per_computed: &[f64], deals: &[Deal], hero: Player, out: &mut [f64]) {
    let len = out.len();
    out.fill(0.0);
    for deal in deals {
        let values = &per_computed[deal.computed * len..][..len];
        match &deal.mirror {
            None => add(out, values),
            Some(mirror) => {
                for (out, &from) in out.iter_mut().zip(mirror.slots(hero)) {
                    *out += values[from];
                }
            }
        }
    }
}
