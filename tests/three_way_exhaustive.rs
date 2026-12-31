//! 세 명의 올인 승률표 전체를 확인한다. 표를 만드는 데 오래 걸려 보통 때는 돌리지 않는다.
//!
//! 예제 `three_way_table`로 만들어 둔 파일이 있으면 그것을 확인하고, 없으면 처음부터 계산한다.
//! `THREE_WAY_TABLE=<파일> cargo test --release --test three_way_exhaustive -- --ignored --nocapture`

use std::time::Instant;

use gto_solver::{Card, CardSet, Combo, HandClass, ThreeWayEquities, evaluate};
use rayon::prelude::*;

#[test]
#[ignore = "표 전체를 계산해 오래 걸린다"]
fn the_whole_table_is_exact() {
    let started = Instant::now();
    let table = match std::env::var_os("THREE_WAY_TABLE") {
        Some(path) => ThreeWayEquities::from_bytes(&std::fs::read(path).unwrap()).unwrap(),
        None => ThreeWayEquities::compute(0),
    };
    println!("표를 준비하는 데 {:.0}초", started.elapsed().as_secs_f64());

    // 있을 수 있는 셋이면 세 사람의 몫을 더한 것이 팟 전부다.
    let classes: Vec<HandClass> = HandClass::all().collect();
    let checked: usize = (0..classes.len())
        .into_par_iter()
        .map(|i| {
            let mut checked = 0;
            for j in i..classes.len() {
                for k in j..classes.len() {
                    let [a, b, c] = [i, j, k].map(|index| classes[index]);
                    let mine = table.matchup(a, b, c);
                    let others = table.matchup(b, a, c).sixths + table.matchup(c, a, b).sixths;
                    assert_eq!(mine.sixths + others, 6 * mine.total(), "{a} {b} {c}");
                    checked += 1;
                }
            }
            checked
        })
        .sum();
    println!("셋 {checked}가지에서 몫의 합이 팟과 같다");

    // 몇 셋은 보드를 하나하나 깔아 센다. 카드를 나눠 가질 수 있는 셋과 자주 비기는 셋을 넣었다.
    for names in [
        ["AA", "KK", "QQ"],
        ["AKs", "AKo", "AA"],
        ["T9s", "98s", "T8s"],
        ["22", "A2o", "32s"],
    ] {
        let [a, b, c] = names.map(|name| name.parse::<HandClass>().unwrap());
        let matchup = table.matchup(a, b, c);
        assert_eq!(matchup.sixths, count_one_by_one(a, b, c), "{names:?}");
        println!("{names:?}: {:.4}", matchup.equity().unwrap());
    }
}

/// `a`가 얻는 몫의 합을 정의대로 센다.
fn count_one_by_one(a: HandClass, b: HandClass, c: HandClass) -> u64 {
    let set = |combo: Combo| -> CardSet { combo.cards().into_iter().collect() };
    let mut deals = Vec::new();
    for x in a.combos() {
        for y in b.combos().filter(|y| !y.overlaps(set(x))) {
            let seen: CardSet = x.cards().into_iter().chain(y.cards()).collect();
            deals.extend(c.combos().filter(|z| !z.overlaps(seen)).map(|z| [x, y, z]));
        }
    }
    let share = |hands: &[Combo; 3], board: &[Card]| {
        let ranks = hands.map(|hand| evaluate(board.iter().copied().chain(hand.cards()).collect()));
        let best = ranks[1].max(ranks[2]);
        match ranks[0].cmp(&best) {
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Greater => 6,
            std::cmp::Ordering::Equal if ranks[1] == ranks[2] => 2,
            std::cmp::Ordering::Equal => 3,
        }
    };
    deals
        .par_iter()
        .map(|hands| {
            let seen: CardSet = hands.iter().flat_map(|hand| hand.cards()).collect();
            let deck: Vec<Card> = (0..52)
                .filter_map(Card::from_index)
                .filter(|&card| !seen.contains(card))
                .collect();
            let mut total = 0;
            for i in 0..deck.len() {
                for j in 0..i {
                    for k in 0..j {
                        for l in 0..k {
                            for m in 0..l {
                                let board = [i, j, k, l, m].map(|index| deck[index]);
                                total += share(hands, &board);
                            }
                        }
                    }
                }
            }
            total
        })
        .sum()
}
