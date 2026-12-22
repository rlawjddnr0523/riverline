//! 전수 집계. 오래 걸리므로 기본 실행에서 빠진다.
//! `cargo test --release --test evaluator_exhaustive -- --ignored`

use gto_solver::{Card, CardSet, HandCategory, evaluate};

fn count_from(start: usize, set: CardSet, left: usize, counts: &mut [u64; 9]) {
    if left == 0 {
        counts[evaluate(set).category() as usize] += 1;
        return;
    }
    for index in start..=52 - left {
        let mut next = set;
        next.insert(Card::from_index(index).unwrap());
        count_from(index + 1, next, left - 1, counts);
    }
}

#[test]
#[ignore = "7장 조합 133,784,560개를 전수 평가한다. 릴리스 빌드로 실행할 것"]
fn category_counts_over_all_seven_card_combinations() {
    use HandCategory::*;
    let mut counts = [0; 9];
    count_from(0, CardSet::default(), 7, &mut counts);

    let expected = [
        (StraightFlush, 41_584),
        (Quads, 224_848),
        (FullHouse, 3_473_184),
        (Flush, 4_047_644),
        (Straight, 6_180_020),
        (Trips, 6_461_620),
        (TwoPair, 31_433_400),
        (OnePair, 58_627_800),
        (HighCard, 23_294_460),
    ];
    for (category, count) in expected {
        assert_eq!(counts[category as usize], count, "{category:?}");
    }
    assert_eq!(counts.iter().sum::<u64>(), 133_784_560);
}
