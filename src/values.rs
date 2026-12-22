//! 콤보 1,326개의 값을 담는 배열과 원소별 연산.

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
