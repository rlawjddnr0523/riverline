//! 핸드 클래스끼리의 올인 승률표.
//!
//! 표를 만드는 코드의 묶기와 누적을 쓰지 않고, 콤보 쌍마다 보드를 모두 깔아 보는 단순 계산과
//! 비교한다. 1스레드 전체 계산은 기본 실행에서 빠진다.
//! `cargo test --release --test all_in -- --ignored`

use std::cmp::Ordering;

use gto_solver::{Card, CardSet, HandClass, all_in_matchup, compute_all_in_table, evaluate};
use rayon::prelude::*;

const SAVED: &[u8] = include_bytes!("../data/all_in_equity.bin");

fn class(text: &str) -> HandClass {
    text.parse().unwrap()
}

fn equity(a: &str, b: &str) -> f64 {
    all_in_matchup(class(a), class(b)).equity()
}

/// `name`에 해당하는 홀카드를 52장에서 직접 고른다.
fn hole_cards(name: &str) -> Vec<[Card; 2]> {
    let ranks: Vec<u8> = name
        .chars()
        .take(2)
        .map(|c| "23456789TJQKA".find(c).unwrap() as u8)
        .collect();
    let mut hands = Vec::new();
    for high in (0..52).filter_map(Card::from_index) {
        for low in (0..52).filter_map(Card::from_index) {
            let suited = high.suit() == low.suit();
            let fits = high.rank() == ranks[0]
                && low.rank() == ranks[1]
                && match name.get(2..) {
                    Some("s") => suited,
                    Some("o") => !suited,
                    // 페어는 같은 콤보를 한 번만 센다.
                    _ => high > low,
                };
            if fits {
                hands.push([high, low]);
            }
        }
    }
    hands
}

/// 남은 48장에서 보드 5장을 모두 골라 (승, 무승부)를 센다.
fn count_all_boards(x: [Card; 2], y: [Card; 2]) -> (u64, u64) {
    let (x_set, y_set): (CardSet, CardSet) = (x.into_iter().collect(), y.into_iter().collect());
    let rest: Vec<Card> = (0..52)
        .filter_map(Card::from_index)
        .filter(|&card| !x_set.contains(card) && !y_set.contains(card))
        .collect();
    assert_eq!(rest.len(), 48);

    let (mut wins, mut ties) = (0, 0);
    let mut count = |board: CardSet| {
        let [mine, theirs] = [x, y].map(|hole| {
            let mut seven = board;
            seven.insert(hole[0]);
            seven.insert(hole[1]);
            evaluate(seven)
        });
        match mine.cmp(&theirs) {
            Ordering::Greater => wins += 1,
            Ordering::Equal => ties += 1,
            Ordering::Less => {}
        }
    };
    let with = |mut board: CardSet, index: usize| {
        board.insert(rest[index]);
        board
    };
    for a in 0..48 {
        let one = with(CardSet::default(), a);
        for b in a + 1..48 {
            let two = with(one, b);
            for c in b + 1..48 {
                let three = with(two, c);
                for d in c + 1..48 {
                    let four = with(three, d);
                    for e in d + 1..48 {
                        count(with(four, e));
                    }
                }
            }
        }
    }
    (wins, ties)
}

#[test]
fn table_matches_dealing_every_board_for_every_combo_pair() {
    let matchups = [
        ("AA", "KK"),
        ("AA", "AA"),
        ("AKs", "QQ"),
        ("AKs", "AKs"),
        ("AKs", "AQo"),
        ("AKo", "KK"),
        ("AKo", "AKo"),
        ("AKo", "QJs"),
        ("22", "AKs"),
        ("72o", "AA"),
        ("JTs", "T9o"),
        ("32s", "32o"),
        ("KQo", "A5s"),
    ];
    for (a, b) in matchups {
        let pairs: Vec<_> = hole_cards(a)
            .into_iter()
            .flat_map(|x| hole_cards(b).into_iter().map(move |y| (x, y)))
            .filter(|(x, y)| x.iter().all(|card| !y.contains(card)))
            .collect();
        let (wins, ties) = pairs
            .par_iter()
            .map(|&(x, y)| count_all_boards(x, y))
            .reduce(|| (0, 0), |l, r| (l.0 + r.0, l.1 + r.1));

        let saved = all_in_matchup(class(a), class(b));
        assert_eq!(
            (
                saved.combo_pairs as usize,
                u64::from(saved.wins),
                u64::from(saved.ties)
            ),
            (pairs.len(), wins, ties),
            "{a} 대 {b}"
        );
    }
}

#[test]
fn both_sides_of_every_matchup_add_up_to_the_whole() {
    for a in HandClass::all() {
        for b in HandClass::all() {
            let (ab, ba) = (all_in_matchup(a, b), all_in_matchup(b, a));
            assert_eq!(ab.combo_pairs, ba.combo_pairs, "{a} {b}");
            assert_eq!(ab.ties, ba.ties, "{a} {b}");
            assert_eq!(
                u64::from(ab.wins) + u64::from(ba.wins) + u64::from(ab.ties),
                ab.total(),
                "{a} {b}"
            );
            assert!((ab.equity() + ba.equity() - 1.0).abs() < 1e-15, "{a} {b}");
        }
    }
}

#[test]
fn combo_pairs_add_up_to_every_pair_of_disjoint_combos() {
    let total: u64 = HandClass::all()
        .flat_map(|a| HandClass::all().map(move |b| (a, b)))
        .map(|(a, b)| u64::from(all_in_matchup(a, b).combo_pairs))
        .sum();
    assert_eq!(total, 1_326 * 1_225);
}

#[test]
fn saved_table_is_what_the_code_computes_now() {
    assert!(
        compute_all_in_table(0) == SAVED,
        "`cargo run --release --example all_in_table`로 다시 만들 것"
    );
}

#[test]
#[ignore = "전체 표를 한 스레드로 계산한다. 릴리스 빌드로 실행할 것"]
fn whole_table_on_one_thread_is_the_saved_one() {
    assert!(compute_all_in_table(1) == SAVED);
}

/// 널리 알려진 값(%)과 대강 맞는지 본다.
#[test]
fn equities_are_close_to_well_known_values() {
    for (a, b, percent) in [
        ("AA", "KK", 81.9),
        ("AKs", "QQ", 46.0),
        ("AKo", "QQ", 43.0),
        ("JJ", "AKo", 56.9),
        ("AA", "AKs", 87.9),
    ] {
        let got = 100.0 * equity(a, b);
        assert!((got - percent).abs() < 0.5, "{a} 대 {b}: {got:.2}");
    }
    // 아무 두 장을 상대로 한 값.
    for (a, percent) in [
        ("AA", 85.2),
        ("KK", 82.4),
        ("AKs", 67.0),
        ("72o", 34.6),
        ("32o", 32.3),
    ] {
        let (mut won, mut total) = (0.0, 0.0);
        for b in HandClass::all() {
            let matchup = all_in_matchup(class(a), b);
            won += matchup.equity() * f64::from(matchup.combo_pairs);
            total += f64::from(matchup.combo_pairs);
        }
        let got = 100.0 * won / total;
        println!("{a} 대 아무 두 장: {got:.2}%");
        assert!((got - percent).abs() < 0.5, "{a}: {got:.2}");
    }
}
