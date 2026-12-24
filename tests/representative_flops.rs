//! 플랍별 승률과 대표 플랍.
//!
//! 플랍별 승률은 묶기와 누적을 쓰지 않고, 턴·리버를 모두 깔아 콤보 쌍마다 비교하는 단순 계산과
//! 견준다. 플랍 1,755가지를 모두 세는 검증은 기본 실행에서 빠진다(11스레드에서 3분 안팎).
//! `cargo test --release --test representative_flops -- --ignored`

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use gto_solver::{
    Card, CardSet, Combo, FlopEquities, FlopList, FlopSearch, HandClass, RepresentativeFlop,
    SelectedFlop, all_in_matchup, canonical_flops, evaluate, flop_error, optimize_flop_weights,
    parse_cards, representative_flops, select_flops,
};
use rayon::prelude::*;

const CLASSES: usize = HandClass::COUNT;
const CELLS: usize = CLASSES * CLASSES;

type Flop = [Card; 3];

fn flop(text: &str) -> Flop {
    parse_cards(text).unwrap().try_into().unwrap()
}

fn cards() -> impl Iterator<Item = Card> {
    (0..52).filter_map(Card::from_index)
}

/// 수트 24가지 바꾸기 중 카드 번호가 가장 앞서는 모양. 수트만 다른 플랍은 같은 값이 된다.
fn suit_free(flop: Flop) -> [usize; 3] {
    let mut forms = Vec::new();
    for a in 0..4 {
        for b in (0..4).filter(|&b| b != a) {
            for c in (0..4).filter(|&c| c != a && c != b) {
                let suits = [a, b, c, 6 - a - b - c];
                let mut form =
                    flop.map(|card| usize::from(card.rank()) * 4 + suits[usize::from(card.suit())]);
                form.sort_unstable();
                forms.push(form);
            }
        }
    }
    forms.into_iter().min().unwrap()
}

#[test]
fn canonical_flops_stand_for_every_flop_once() {
    let mut all = BTreeMap::new();
    for a in cards() {
        for b in cards().filter(|&b| b > a) {
            for c in cards().filter(|&c| c > b) {
                *all.entry(suit_free([a, b, c])).or_insert(0u32) += 1;
            }
        }
    }

    let flops = canonical_flops();
    assert_eq!(flops.len(), 1_755);
    assert_eq!(flops.iter().map(|&(_, count)| count).sum::<u32>(), 22_100);
    let ours: BTreeMap<_, _> = flops
        .iter()
        .map(|&(flop, count)| (suit_free(flop), count))
        .collect();
    assert_eq!(ours, all);
}

/// 플랍에 턴·리버를 모두 깔고, 콤보 쌍마다 핸드 랭크를 비교해 클래스 쌍의 (승, 무승부, 전체)를
/// 센다.
fn count_every_runout(flop: Flop) -> Vec<[u64; 3]> {
    let dead: CardSet = flop.into_iter().collect();
    let rest: Vec<Card> = cards().filter(|&card| !dead.contains(card)).collect();
    let runouts: Vec<(Card, Card)> = rest
        .iter()
        .flat_map(|&turn| rest.iter().map(move |&river| (turn, river)))
        .filter(|(turn, river)| turn < river)
        .collect();
    assert_eq!(runouts.len(), 1_176);

    let combos: Vec<(CardSet, [Card; 2], usize)> = (0..Combo::COUNT)
        .map(|index| Combo::from_index(index).unwrap())
        .filter(|combo| !combo.overlaps(dead))
        .map(|combo| {
            let held = combo.cards().into_iter().collect();
            (held, combo.cards(), HandClass::from(combo).index())
        })
        .collect();

    runouts
        .par_iter()
        .fold(
            || vec![[0u64; 3]; CELLS],
            |mut cells, &(turn, river)| {
                let mut board = dead;
                board.insert(turn);
                board.insert(river);
                let live: Vec<_> = combos
                    .iter()
                    .filter(|(_, hole, _)| !hole.contains(&turn) && !hole.contains(&river))
                    .map(|&(held, hole, class)| {
                        let mut seven = board;
                        seven.insert(hole[0]);
                        seven.insert(hole[1]);
                        (held, hole, class, evaluate(seven))
                    })
                    .collect();
                for &(held, _, class, mine) in &live {
                    for &(_, other, other_class, theirs) in &live {
                        if held.contains(other[0]) || held.contains(other[1]) {
                            continue;
                        }
                        let cell = &mut cells[class * CLASSES + other_class];
                        match mine.cmp(&theirs) {
                            Ordering::Greater => cell[0] += 1,
                            Ordering::Equal => cell[1] += 1,
                            Ordering::Less => {}
                        }
                        cell[2] += 1;
                    }
                }
                cells
            },
        )
        .reduce(
            || vec![[0u64; 3]; CELLS],
            |mut left, right| {
                for (a, b) in left.iter_mut().zip(right) {
                    for (a, b) in a.iter_mut().zip(b) {
                        *a += b;
                    }
                }
                left
            },
        )
}

fn assert_counts(equities: &FlopEquities, at: usize, expected: &[[u64; 3]]) {
    for a in HandClass::all() {
        for b in HandClass::all() {
            let got = equities.matchup(at, a, b);
            assert_eq!(
                [u64::from(got.wins), u64::from(got.ties), got.total()],
                expected[a.index() * CLASSES + b.index()],
                "{:?}: {a} 대 {b}",
                equities.flops()[at].0
            );
        }
    }
}

/// 턴·리버를 묶는 방법이 플랍의 수트 구성과 페어에 따라 다르므로 여러 모양을 본다.
#[test]
fn flop_counts_match_comparing_every_combo_pair_on_every_runout() {
    let flops = ["Ks7d2c", "Ts9s4d", "Qh8h3h", "7s7d2s", "5c5d5h"].map(|text| (flop(text), 1));
    let equities = FlopEquities::compute(&flops, 0);
    for (at, &(cards, _)) in flops.iter().enumerate() {
        assert_counts(&equities, at, &count_every_runout(cards));
    }
}

/// 플랍의 수트 구성과 페어의 비율. 모노톤, 투톤, 페어가 있는 순이다.
fn shares(flops: impl Iterator<Item = (Flop, f64)>) -> [f64; 3] {
    let mut shares = [0.0; 3];
    for (flop, weight) in flops {
        let suits: HashSet<_> = flop.iter().map(|card| card.suit()).collect();
        let ranks: HashSet<_> = flop.iter().map(|card| card.rank()).collect();
        for (share, is) in
            shares
                .iter_mut()
                .zip([suits.len() == 1, suits.len() == 2, ranks.len() < 3])
        {
            if is {
                *share += weight;
            }
        }
    }
    shares
}

/// 가중치를 준 플랍들의 비율이 전체와 가장 크게 다른 만큼.
fn off_the_whole(flops: impl Iterator<Item = (Flop, f64)>) -> f64 {
    let whole = shares(
        canonical_flops()
            .into_iter()
            .map(|(flop, count)| (flop, f64::from(count) / 22_100.0)),
    );
    shares(flops)
        .iter()
        .zip(whole)
        .map(|(got, whole)| (got - whole).abs())
        .fold(0.0, f64::max)
}

#[test]
fn a_search_depends_on_the_seed_alone() {
    // 전체를 세지 않도록 후보를 고루 뽑는다.
    let candidates: Vec<_> = canonical_flops().into_iter().step_by(29).collect();
    let equities = FlopEquities::compute(&candidates, 0);

    // 저장해 둔 값을 다시 읽어도 같다.
    let bytes = equities.to_bytes();
    let loaded = FlopEquities::from_bytes(&candidates, &bytes).unwrap();
    assert!(loaded.to_bytes() == bytes);
    assert!(FlopEquities::from_bytes(&candidates, &bytes[1..]).is_none());

    for balance in [false, true] {
        let search = FlopSearch {
            count: 12,
            seed: 7,
            balance,
            starts: 4,
            kicks: 3,
            threads: 1,
        };
        let selected = select_flops(&equities, &search);
        for threads in [3, 8] {
            let again = select_flops(&loaded, &FlopSearch { threads, ..search });
            assert_eq!(again, selected, "{balance} {threads}");
        }

        assert_eq!(selected.len(), 12);
        assert!(selected.iter().all(|s| s.weight > 0.0));
        assert!((selected.iter().map(|s| s.weight).sum::<f64>() - 1.0).abs() < 1e-12);
        assert!(selected.windows(2).all(|pair| pair[0].flop < pair[1].flop));
        let off = off_the_whole(
            selected
                .iter()
                .map(|s| (equities.flops()[s.flop].0, s.weight)),
        );
        if balance {
            // 벌점으로 맞추는 것이라 후보가 적으면 조금 남는다.
            assert!(off < 1e-4, "{off}");
        } else {
            assert!(off > 1e-3, "{off}");
        }
    }
}

/// 저장된 목록의 플랍만 센다.
fn saved_equities(list: &[RepresentativeFlop]) -> FlopEquities {
    let flops: Vec<_> = list.iter().map(|flop| (flop.cards, 1)).collect();
    FlopEquities::compute(&flops, 0)
}

#[test]
fn saved_lists_are_close_to_the_whole() {
    let canonical: HashSet<Flop> = canonical_flops().iter().map(|&(flop, _)| flop).collect();
    for (list, count, limit) in [
        (FlopList::Thirty, 30, 0.0085),
        (FlopList::Hundred, 100, 0.0032),
    ] {
        let flops = representative_flops(list);
        assert_eq!(flops.len(), count);
        assert!(flops.iter().all(|flop| flop.weight > 0.0));
        assert!((flops.iter().map(|flop| flop.weight).sum::<f64>() - 1.0).abs() < 1e-12);
        assert!(flops.iter().all(|flop| canonical.contains(&flop.cards)));
        let distinct: HashSet<_> = flops.iter().map(|flop| flop.cards).collect();
        assert_eq!(distinct.len(), count);
        let off = off_the_whole(flops.iter().map(|flop| (flop.cards, flop.weight)));
        assert!(off < 1e-5, "{count}: {off}");

        let equities = saved_equities(flops);
        let selected: Vec<_> = flops
            .iter()
            .enumerate()
            .map(|(flop, saved)| SelectedFlop {
                flop,
                weight: saved.weight,
            })
            .collect();
        let error = flop_error(&equities, &selected);
        println!("{count}개: {error:?}, 비율 편차 {off:e}");
        assert!(error.rms < limit, "{count}: {error:?}");

        // 저장된 가중치는 지금 코드가 이 플랍들에 내는 값이다.
        let indices: Vec<_> = (0..count).collect();
        let weights = optimize_flop_weights(&equities, &indices, true);
        for (weight, saved) in weights.iter().zip(flops) {
            assert!((weight - saved.weight).abs() < 1e-9, "{:?}", saved.cards);
        }
    }
}

#[test]
#[ignore = "플랍 1,755가지를 모두 세고 두 목록을 다시 고른다. 릴리스 빌드로 실행할 것"]
fn whole_flops_add_up_to_the_table_and_reproduce_the_saved_lists() {
    let flops = canonical_flops();
    let equities = FlopEquities::compute(&flops, 0);

    // 보드 하나에는 플랍이 10가지 들어 있어, 모든 플랍을 더하면 표의 10배다.
    for a in HandClass::all() {
        for b in HandClass::all() {
            let mut sum = [0u64; 3];
            for (at, &(_, count)) in flops.iter().enumerate() {
                let got = equities.matchup(at, a, b);
                for (sum, value) in
                    sum.iter_mut()
                        .zip([got.wins.into(), got.ties.into(), got.total()])
                {
                    *sum += u64::from(count) * value;
                }
            }
            let table = all_in_matchup(a, b);
            assert_eq!(
                sum,
                [table.wins.into(), table.ties.into(), table.total()].map(|v: u64| 10 * v),
                "{a} 대 {b}"
            );
        }
    }

    for list in [FlopList::Thirty, FlopList::Hundred] {
        let selected: Vec<_> = select_flops(&equities, &FlopSearch::saved(list))
            .into_iter()
            .map(|s| RepresentativeFlop {
                cards: flops[s.flop].0,
                weight: s.weight,
            })
            .collect();
        assert!(
            selected == representative_flops(list),
            "`cargo run --release --example representative_flops`로 다시 만들 것"
        );
    }
}
