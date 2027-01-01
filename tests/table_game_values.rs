//! 여러 명이 앉은 게임의 손익을 정의대로 하나하나 더한 값과 비교한다.
//!
//! 끝나는 곳마다 사람들의 클래스를 모두 넣어 본다. 자리마다 승률이 다르게 쓰이므로, 자리나 상대의 순서를
//! 바꿔 읽으면 여기서 드러난다.

use gto_solver::{
    CardSet, Combo, HandClass, PreflopActions, PreflopError, PreflopGame, PreflopStrategy,
    RivalOverlap, Seat, TableEnd, TableGame, TableModel, TableSolveConfig, ThreeWayEquities,
    ThreeWayFavorite, all_in_matchup,
};
use rayon::prelude::*;

const CLASSES: usize = HandClass::COUNT;
const FACTOR: f64 = PreflopGame::DEFAULT_OOP_FACTOR;
/// 둘이 볼 때의 수와 섞어 쓰면 드러나도록 다르게 둔다.
const THREE_WAY_FACTOR: f64 = 0.7;

/// 셋의 승률 대신 쓰는 아무 수. 두 상대를 바꿔도 같다.
fn odd_share(own: usize, a: usize, b: usize) -> f64 {
    ((own * 7_919 + (a + b) * 104_729 + a * b * 31) % 1_000 + 1) as f64
}

fn odd_equities() -> ThreeWayEquities {
    let mut bytes = Vec::new();
    for own in 0..CLASSES {
        for a in 0..CLASSES {
            for b in a..CLASSES {
                bytes.extend((odd_share(own, a, b) as u64).to_le_bytes());
            }
        }
    }
    ThreeWayEquities::from_bytes(&bytes).unwrap()
}

/// 플랍부터 행동하는 순서.
fn acts(seat: Seat) -> usize {
    match seat {
        Seat::Sb => 0,
        Seat::Bb => 1,
        _ => 2 + Seat::ALL.iter().position(|&other| other == seat).unwrap(),
    }
}

/// 둘이 남았을 때 `own`이 얻는 몫.
fn two_way(end: &TableEnd, own: (Seat, usize), rival: (Seat, usize)) -> f64 {
    let class = |index| HandClass::from_index(index).unwrap();
    let equity = all_in_matchup(class(own.1), class(rival.1)).equity();
    let (mine, theirs) = if end.all_in {
        (equity, 1.0 - equity)
    } else if acts(own.0) < acts(rival.0) {
        (FACTOR * equity, 1.0 - equity)
    } else {
        (equity, FACTOR * (1.0 - equity))
    };
    mine / (mine + theirs)
}

/// 셋이 플랍을 보는 `end`에서 승률을 그대로 쓰는 사람.
fn favorite(game: &TableGame, end: &TableEnd, rule: ThreeWayFavorite) -> Seat {
    match rule {
        ThreeWayFavorite::LastToAct => *end.left.iter().max_by_key(|&&seat| acts(seat)).unwrap(),
        ThreeWayFavorite::Raiser => {
            let steps: Vec<&str> = end.path.split('/').collect();
            let raise = steps.iter().rposition(|step| step.starts_with("raise"));
            let path = steps[..raise.unwrap()].join("/");
            let taken = game.decisions().iter().find(|d| d.path == path);
            taken.unwrap().seat
        }
    }
}

/// 셋이 남았을 때 첫 번째가 얻는 몫. 올인하지 않았으면 `favorite`의 승률만 그대로 쓴다.
fn three_way(favorite: Option<Seat>, hands: [(Seat, usize); 3]) -> f64 {
    let part = |own: usize| {
        let [a, b] = [(own + 1) % 3, (own + 2) % 3];
        let weight = if favorite.is_none_or(|seat| seat == hands[own].0) {
            1.0
        } else {
            THREE_WAY_FACTOR
        };
        weight * odd_share(hands[own].1, hands[a].1, hands[b].1)
    };
    part(0) / (part(0) + part(1) + part(2))
}

/// 자기 클래스가 정해졌을 때 두 상대가 그 클래스들을 들 확률. 콤보를 하나하나 센다.
fn deals(overlap: RivalOverlap) -> Vec<Vec<Vec<f64>>> {
    let one = |own: HandClass, rival: HandClass| {
        let combos = own.combo_count() as f64 * 1_225.0;
        f64::from(all_in_matchup(own, rival).combo_pairs) / combos
    };
    let classes: Vec<HandClass> = HandClass::all().collect();
    let cards = |combo: Combo| -> CardSet { combo.cards().into_iter().collect() };
    classes
        .par_iter()
        .map(|&own| {
            let mut table = vec![vec![0.0; CLASSES]; CLASSES];
            if overlap == RivalOverlap::Ignored {
                for (row, &a) in table.iter_mut().zip(&classes) {
                    for (cell, &b) in row.iter_mut().zip(&classes) {
                        *cell = one(own, a) * one(own, b);
                    }
                }
                return table;
            }
            let mine = cards(own.combos().last().unwrap());
            for first in (0..Combo::COUNT).filter_map(Combo::from_index) {
                if first.overlaps(mine) {
                    continue;
                }
                for second in (0..Combo::COUNT).filter_map(Combo::from_index) {
                    if !second.overlaps(mine) && !second.overlaps(cards(first)) {
                        let [a, b] = [first, second].map(|combo| HandClass::from(combo).index());
                        table[a][b] += 1.0 / (1_225.0 * 1_128.0);
                    }
                }
            }
            table
        })
        .collect()
}

#[test]
fn values_match_a_sum_over_every_class_triple() {
    let equities = odd_equities();
    let actions = PreflopActions::default();
    for (overlap, three_way_favorite) in [
        (RivalOverlap::Excluded, ThreeWayFavorite::LastToAct),
        (RivalOverlap::Ignored, ThreeWayFavorite::LastToAct),
        (RivalOverlap::Excluded, ThreeWayFavorite::Raiser),
    ] {
        let model = TableModel {
            oop_factor: FACTOR,
            three_way_factor: THREE_WAY_FACTOR,
            three_way_favorite,
            overlap,
        };
        let game = TableGame::many(3, 15.0, &actions, &model, &equities).unwrap();
        let config = TableSolveConfig {
            target_gain_bb: 0.0,
            max_iterations: 3,
            ..TableSolveConfig::default()
        };
        let solution = game.solve(&config).unwrap();
        let deals = deals(overlap);
        let mut expected = [0.0; 3];
        for end in game.ends() {
            let plays = plays(&game, &solution.strategy, end);
            let favorite = (end.left.len() == 3 && !end.all_in)
                .then(|| favorite(&game, end, three_way_favorite));
            for (hero, expected) in expected.iter_mut().enumerate() {
                *expected += sum_over_triples(game.seats(), end, favorite, &plays, hero, &deals);
            }
        }
        for (ours, expected) in solution.values.average_evs.iter().zip(expected) {
            assert!((ours - expected).abs() < 1e-5, "{ours} {expected}");
        }
    }
}

/// 자리마다, 클래스마다 `end`에 이르는 행동만 할 확률.
fn plays(game: &TableGame, strategy: &PreflopStrategy, end: &TableEnd) -> Vec<Vec<f64>> {
    let mut plays = vec![vec![1.0; CLASSES]; game.seats().len()];
    let steps: Vec<&str> = end.path.split('/').collect();
    for (step, name) in steps.iter().enumerate() {
        let path = steps[..step].join("/");
        // 셋이 올인한 뒤의 폴드는 다른 수가 없어 결정이 아니다.
        let Some(at) = game.decisions().iter().position(|d| d.path == path) else {
            assert_eq!(*name, "fold");
            continue;
        };
        let taken = &game.decisions()[at];
        let action = taken.actions.iter().position(|a| a.to_string() == *name);
        let seat = game
            .seats()
            .iter()
            .position(|&seat| seat == taken.seat)
            .unwrap();
        for (play, frequency) in plays[seat]
            .iter_mut()
            .zip(&strategy.frequencies[at][action.unwrap()])
        {
            *play *= frequency;
        }
    }
    plays
}

/// `hero`의 손익 가운데 `end`에서 끝나는 몫.
fn sum_over_triples(
    seats: &[Seat],
    end: &TableEnd,
    favorite: Option<Seat>,
    plays: &[Vec<f64>],
    hero: usize,
    deals: &[Vec<Vec<f64>>],
) -> f64 {
    let pot: f64 = end.put.iter().sum();
    let put = end.put[hero];
    let [first, second] = [(hero + 1) % 3, (hero + 2) % 3];
    let stays = |index: usize| end.left.contains(&seats[index]);
    (0..CLASSES)
        .into_par_iter()
        .map(|own| {
            let mine = (seats[hero], own);
            let versus = |rival: usize| -> Vec<f64> {
                (0..CLASSES)
                    .map(|class| two_way(end, mine, (seats[rival], class)))
                    .collect()
            };
            let (one, other) = (versus(first), versus(second));
            let mut total = 0.0;
            for a in 0..CLASSES {
                for b in 0..CLASSES {
                    let share = match (stays(hero), stays(first), stays(second)) {
                        (false, ..) => 0.0,
                        (true, false, false) => 1.0,
                        (true, true, false) => one[a],
                        (true, false, true) => other[b],
                        (true, true, true) => {
                            three_way(favorite, [mine, (seats[first], a), (seats[second], b)])
                        }
                    };
                    total +=
                        deals[own][a][b] * plays[first][a] * plays[second][b] * (pot * share - put);
                }
            }
            let dealt = HandClass::from_index(own).unwrap().combo_count() as f64 / 1_326.0;
            dealt * plays[hero][own] * total
        })
        .sum()
}

/// 넷부터는 폴드한 사람마다 따로, 나와 겹치지 않는 패로 폴드했을 확률을 곱한다.
#[test]
fn four_seats_match_a_sum_over_the_players_left() {
    let deal: Vec<Vec<f64>> = HandClass::all()
        .map(|own| {
            let combos = own.combo_count() as f64 * 1_225.0;
            HandClass::all()
                .map(|rival| f64::from(all_in_matchup(own, rival).combo_pairs) / combos)
                .collect()
        })
        .collect();
    let equities = odd_equities();
    let actions = PreflopActions::default();
    for three_way_favorite in [ThreeWayFavorite::LastToAct, ThreeWayFavorite::Raiser] {
        let model = TableModel {
            oop_factor: FACTOR,
            three_way_factor: THREE_WAY_FACTOR,
            three_way_favorite,
            overlap: RivalOverlap::Ignored,
        };
        let game = TableGame::many(4, 15.0, &actions, &model, &equities).unwrap();
        let config = TableSolveConfig {
            target_gain_bb: 0.0,
            max_iterations: 2,
            ..TableSolveConfig::default()
        };
        let solution = game.solve(&config).unwrap();
        let mut expected = [0.0; 4];
        for end in game.ends() {
            let plays = plays(&game, &solution.strategy, end);
            let favorite = (end.left.len() == 3 && !end.all_in)
                .then(|| favorite(&game, end, three_way_favorite));
            for (hero, expected) in expected.iter_mut().enumerate() {
                *expected +=
                    sum_over_players_left(game.seats(), end, favorite, &plays, hero, &deal);
            }
        }
        for (ours, expected) in solution.values.average_evs.iter().zip(expected) {
            assert!((ours - expected).abs() < 1e-5, "{ours} {expected}");
        }
    }
}

fn sum_over_players_left(
    seats: &[Seat],
    end: &TableEnd,
    favorite: Option<Seat>,
    plays: &[Vec<f64>],
    hero: usize,
    deal: &[Vec<f64>],
) -> f64 {
    let pot: f64 = end.put.iter().sum();
    let put = end.put[hero];
    let (left, folded): (Vec<usize>, Vec<usize>) = (0..seats.len())
        .filter(|&index| index != hero)
        .partition(|&index| end.left.contains(&seats[index]));
    let hero_left = end.left.contains(&seats[hero]);
    (0..CLASSES)
        .into_par_iter()
        .map(|own| {
            let come = |rival: usize| -> f64 {
                (0..CLASSES)
                    .map(|class| deal[own][class] * plays[rival][class])
                    .sum()
            };
            let mine = (seats[hero], own);
            let value = match left[..] {
                _ if !hero_left => -put * left.iter().map(|&rival| come(rival)).product::<f64>(),
                [] => pot - put,
                [rival] => (0..CLASSES)
                    .map(|class| {
                        let share = two_way(end, mine, (seats[rival], class));
                        deal[own][class] * plays[rival][class] * (pot * share - put)
                    })
                    .sum(),
                [first, second] => {
                    let mut total = 0.0;
                    for a in 0..CLASSES {
                        let chance = deal[own][a] * plays[first][a];
                        for b in 0..CLASSES {
                            let share =
                                three_way(favorite, [mine, (seats[first], a), (seats[second], b)]);
                            total += chance * deal[own][b] * plays[second][b] * (pot * share - put);
                        }
                    }
                    total
                }
                _ => panic!("셋까지만 남는다"),
            };
            let folds: f64 = folded.iter().map(|&rival| come(rival)).product();
            let dealt = HandClass::from_index(own).unwrap().combo_count() as f64 / 1_326.0;
            dealt * plays[hero][own] * folds * value
        })
        .sum()
}

/// BB가 앤티를 내면 팟이 그만큼 커지고 BB는 그만큼 적게 건다. 사람마다 건 칩을 크기대로 나눈 팟을 하나하나
/// 나눠 준 값과 비교한다.
#[test]
fn a_big_blind_ante_matches_pots_split_by_hand() {
    let (stack, ante) = (6.0, 1.5);
    let equities = odd_equities();
    for players in [3, 4] {
        let game = TableGame::all_in_or_fold(players, stack, ante, &equities).unwrap();
        let config = TableSolveConfig {
            target_gain_bb: 0.0,
            max_iterations: 2,
            ..TableSolveConfig::default()
        };
        let solution = game.solve(&config).unwrap();
        let triples = (players == 3).then(|| deals(RivalOverlap::Excluded));
        let pairs = deals(RivalOverlap::Ignored);
        let bb = players - 1;
        let mut expected = vec![0.0; players];
        for end in game.ends() {
            let plays = plays(&game, &solution.strategy, end);
            let left: Vec<usize> = (0..players)
                .filter(|&at| end.left.contains(&game.seats()[at]))
                .collect();
            // 올인한 사람이 건 칩. 폴드한 사람은 블라인드만 냈고, 앤티는 따로다.
            let bet: Vec<f64> = (0..players)
                .map(|at| match at {
                    _ if left.contains(&at) && left.len() > 1 => {
                        stack - if at == bb { ante } else { 0.0 }
                    }
                    _ if at == bb => 1.0,
                    _ if at + 1 == bb => 0.5,
                    _ => 0.0,
                })
                .collect();
            for (hero, expected) in expected.iter_mut().enumerate() {
                let paid = bet[hero] + if hero == bb { ante } else { 0.0 };
                *expected += (0..CLASSES)
                    .into_par_iter()
                    .map(|own| {
                        // 나머지 사람의 클래스를 모두 넣어 본다. 폴드한 사람이 둘이면 뒤의 사람은 따로 곱한다.
                        let mut rivals: Vec<usize> =
                            (0..players).filter(|&at| at != hero).collect();
                        rivals.sort_by_key(|at| !left.contains(at));
                        let (a, b) = (rivals[0], rivals[1]);
                        let chance = |class: usize| pairs[own][class].iter().sum::<f64>();
                        let come = |at: &usize| -> f64 {
                            (0..CLASSES)
                                .map(|class| chance(class) * plays[*at][class])
                                .sum()
                        };
                        let rest: f64 = rivals[2..].iter().map(come).product();
                        let deal = triples.as_ref().unwrap_or(&pairs);
                        let mut total = 0.0;
                        for x in 0..CLASSES {
                            for y in 0..CLASSES {
                                let hands = [(hero, own), (a, x), (b, y)];
                                let won = won_by_first(game.seats(), end, hands, &left, &bet, ante);
                                total += deal[own][x][y] * plays[a][x] * plays[b][y] * (won - paid);
                            }
                        }
                        let dealt = HandClass::from_index(own).unwrap().combo_count() as f64;
                        dealt / 1_326.0 * plays[hero][own] * total * rest
                    })
                    .sum::<f64>();
            }
        }
        for (ours, expected) in solution.values.average_evs.iter().zip(&expected) {
            assert!(
                (ours - expected).abs() < 1e-5,
                "{players}: {ours} {expected}"
            );
        }
    }
    for ante in [-0.1, 5.5, f64::NAN] {
        assert!(matches!(
            TableGame::all_in_or_fold(3, stack, ante, &equities),
            Err(PreflopError::InvalidAnte(_))
        ));
    }
}

/// `hands`의 첫 사람이 받는 칩. 건 칩이 적은 사람까지의 팟부터 차례로, 그만큼 건 사람끼리 나눈다.
fn won_by_first(
    seats: &[Seat],
    end: &TableEnd,
    hands: [(usize, usize); 3],
    left: &[usize],
    bet: &[f64],
    ante: f64,
) -> f64 {
    let hero = hands[0].0;
    if !left.contains(&hero) {
        return 0.0;
    }
    let mut levels: Vec<f64> = left.iter().map(|&at| bet[at]).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup();
    let (mut won, mut below) = (0.0, 0.0);
    for (step, &level) in levels.iter().enumerate() {
        let mut pot: f64 = bet.iter().map(|bet| bet.min(level) - bet.min(below)).sum();
        if step == 0 {
            pot += ante;
        }
        if step + 1 == levels.len() {
            // 폴드한 사람의 블라인드가 마지막 팟보다 크더라도 남은 사람이 가져간다.
            pot += bet.iter().map(|bet| bet - bet.min(level)).sum::<f64>();
        }
        let inside: Vec<(Seat, usize)> = hands
            .iter()
            .filter(|(at, _)| left.contains(at) && bet[*at] >= level)
            .map(|&(at, class)| (seats[at], class))
            .collect();
        if bet[hero] >= level {
            won += pot
                * match inside[..] {
                    [_] => 1.0,
                    [own, rival] => two_way(end, own, rival),
                    [own, a, b] => three_way(None, [own, a, b]),
                    _ => unreachable!("셋까지만 남는다"),
                };
        }
        below = level;
    }
    won
}
