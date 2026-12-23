//! 콤보 1,326개의 값을 담는 배열과 원소별 연산.

use rayon::prelude::*;

use crate::combo::Combo;

/// 콤보 인덱스마다 값 하나.
pub(crate) type ComboValues = [f64; Combo::COUNT];

pub(crate) const ZEROS: ComboValues = [0.0; Combo::COUNT];

pub(crate) fn product(a: &ComboValues, b: &ComboValues) -> ComboValues {
    let mut product = *a;
    for (a, b) in product.iter_mut().zip(b) {
        *a *= b;
    }
    product
}

pub(crate) fn add(out: &mut ComboValues, values: &ComboValues) {
    for (out, value) in out.iter_mut().zip(values) {
        *out += value;
    }
}

pub(crate) fn dot(a: &ComboValues, b: &ComboValues) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// 카드 `card_count`장 중 한 장이 깔리는 확률을 상대의 도달 확률에 곱한다.
///
/// 두 플레이어의 홀카드 네 장은 깔릴 수 없으므로 실제 후보는 `card_count - 4`장이다. 홀카드와
/// 겹치는 콤보는 다음 보드에서 빠지므로 도달 확률을 따로 지우지 않아도 된다.
pub(crate) fn reach_after_deal(opponent_reach: &ComboValues, card_count: usize) -> ComboValues {
    let share = 1.0 / (card_count - 4) as f64;
    opponent_reach.map(|reach| reach * share)
}

/// 카드마다의 값을 병렬로 구해 `out`에 합한다. 더하는 순서는 카드 순서로 고정해서, 스레드
/// 수나 실행 순서가 달라도 결과가 비트 단위로 같다.
pub(crate) fn sum_in_parallel<T: Send>(
    cards: impl IndexedParallelIterator<Item = T>,
    value: impl Fn(T, &mut ComboValues) + Sync,
    out: &mut ComboValues,
) {
    let per_card: Vec<ComboValues> = cards
        .map(|card| {
            let mut values = ZEROS;
            value(card, &mut values);
            values
        })
        .collect();
    out.fill(0.0);
    for values in &per_card {
        add(out, values);
    }
}
