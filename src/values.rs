//! 콤보마다 값 하나를 담는 배열과 원소별 연산.
//!
//! 배열의 칸은 두 레인지의 합집합에 든 콤보이고, 칸 번호는 [`Layout`](crate::tree::Layout)이
//! 정한다. 길이는 스팟마다 다르며 한 번의 풀이 안에서는 모두 같다.

use rayon::prelude::*;

pub(crate) fn zeros(len: usize) -> Vec<f64> {
    vec![0.0; len]
}

pub(crate) fn product(a: &[f64], b: &[f64]) -> Vec<f64> {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a * b).collect()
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
/// 겹치는 콤보는 다음 보드에서 빠지므로 도달 확률을 따로 지우지 않아도 된다.
pub(crate) fn reach_after_deal(opponent_reach: &[f64], card_count: usize) -> Vec<f64> {
    let share = 1.0 / (card_count - 4) as f64;
    opponent_reach.iter().map(|reach| reach * share).collect()
}

/// 카드마다의 값을 병렬로 구해 `out`에 합한다. 더하는 순서는 카드 순서로 고정해서, 스레드
/// 수나 실행 순서가 달라도 결과가 비트 단위로 같다.
pub(crate) fn sum_in_parallel<T: Send>(
    cards: impl IndexedParallelIterator<Item = T>,
    value: impl Fn(T, &mut [f64]) + Sync,
    out: &mut [f64],
) {
    let len = out.len();
    let per_card: Vec<Vec<f64>> = cards
        .map(|card| {
            let mut values = zeros(len);
            value(card, &mut values);
            values
        })
        .collect();
    out.fill(0.0);
    for values in &per_card {
        add(out, values);
    }
}
