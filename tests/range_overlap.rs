//! 경계 1(스팟 풀이 공개 인터페이스)의 테스트. 두 레인지가 다를 때의 결과를 콤보 쌍을 하나씩
//! 따져 직접 계산한 값과 비교한다.

use std::cmp::Ordering;
use std::collections::HashMap;

use gto_solver::{
    BetSize, BetTree, Card, CardSet, Combo, NodeStrategy, Solution, SpotConfig, evaluate,
    parse_cards, solve,
};

const POT: f64 = 100.0;
const BET: f64 = 100.0;

/// (이름, OOP 레인지, IP 레인지). 모두 카드가 겹치는 콤보가 섞여 있어 블로커 보정이 필요하다.
const RANGES: [(&str, &str, &str); 4] = [
    (
        "일부만 겹침",
        "AA,KQs,76s,JTo:0.5,A4s",
        "AA:0.3,QQ,A5s:0.7,76s,KJs",
    ),
    (
        "전혀 겹치지 않음",
        "AA,KQs,76s,55",
        "QQ,JJ,A5s,T9s,AKo:0.25",
    ),
    ("IP가 훨씬 넓음", "99,A8s,AsKh", "22+,AKo,AQs"),
    ("OOP가 훨씬 넓음", "22+,AKo,AQs", "99,A8s,AsKh"),
];

fn spot(board: &str, oop: &str, ip: &str, bet_tree: BetTree, max_iterations: u32) -> SpotConfig {
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: oop.parse().unwrap(),
        ip_range: ip.parse().unwrap(),
        starting_pot: POT,
        effective_stack: 1000.0,
        bet_tree,
        target_exploitability: 0.0,
        max_iterations,
        ..SpotConfig::default()
    }
}

/// 노드의 콤보별 액션 빈도.
fn frequencies(node: &NodeStrategy) -> HashMap<Combo, Vec<f64>> {
    node.combos
        .iter()
        .map(|c| {
            let row = c.frequencies.iter().map(|&f| f64::from(f));
            (c.combo, row.collect())
        })
        .collect()
}

/// `board`(5장)에서 `hero`가 이기면 1, 비기면 0.5, 지면 0.
fn share(board: &[Card], hero: Combo, villain: Combo) -> f64 {
    let rank = |combo: Combo| evaluate(board.iter().copied().chain(combo.cards()).collect());
    match rank(hero).cmp(&rank(villain)) {
        Ordering::Greater => 1.0,
        Ordering::Equal => 0.5,
        Ordering::Less => 0.0,
    }
}

/// `hero`와 카드가 겹치지 않는 상대 콤보와 그 가중치. `reach`는 상대 콤보가 여기 올 확률이다.
fn matchups(
    hero: Combo,
    opponents: &NodeStrategy,
    reach: impl Fn(Combo) -> f64,
) -> Vec<(Combo, f64)> {
    let cards: CardSet = hero.cards().into_iter().collect();
    opponents
        .combos
        .iter()
        .map(|c| c.combo)
        .filter(|combo| !combo.overlaps(cards))
        .map(|combo| (combo, reach(combo)))
        .collect()
}

#[track_caller]
fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual}, 정답 {expected}"
    );
}

/// 리버에 팟 크기 벳 하나. OOP 체크/벳, IP 체크/벳, 벳마다 폴드/콜.
struct River {
    board: Vec<Card>,
    solution: Solution,
    /// 루트(OOP), `check`(IP), `bet100`(IP), `check/bet100`(OOP).
    oop_first: NodeStrategy,
    ip_after_check: NodeStrategy,
    ip_facing: NodeStrategy,
    oop_facing: NodeStrategy,
}

impl River {
    fn solve(oop: &str, ip: &str) -> River {
        let bet_tree = BetTree {
            river: vec![BetSize::Pot(1.0)],
            raise_cap: 0,
            ..BetTree::default()
        };
        let board = "Ks8d5c3h2s";
        // 반복을 적게 돌려 섞는 전략이 많이 남게 한다.
        let solution = solve(&spot(board, oop, ip, bet_tree, 20)).unwrap();
        River {
            board: parse_cards(board).unwrap(),
            oop_first: solution.root(),
            ip_after_check: solution.node_at("check").unwrap(),
            ip_facing: solution.node_at("bet100").unwrap(),
            oop_facing: solution.node_at("check/bet100").unwrap(),
            solution,
        }
    }

    /// 벳을 콜했을 때의 EV.
    fn called(&self, hero: Combo, villain: Combo) -> f64 {
        share(&self.board, hero, villain) * (POT + 2.0 * BET) - BET
    }

    fn check_ev_and_equity(&self, what: &str) {
        let oop_first = frequencies(&self.oop_first);
        let ip_after_check = frequencies(&self.ip_after_check);
        let ip_facing = frequencies(&self.ip_facing);
        let oop_facing = frequencies(&self.oop_facing);
        let weights = |node: &NodeStrategy| -> HashMap<Combo, f64> {
            node.combos
                .iter()
                .map(|c| (c.combo, f64::from(c.weight)))
                .collect()
        };
        let oop = weights(&self.oop_first);
        let ip = weights(&self.ip_after_check);

        let check = |node: &NodeStrategy,
                     opponents: &NodeStrategy,
                     reach: &dyn Fn(Combo) -> f64,
                     payoff: &dyn Fn(Combo, Combo) -> f64| {
            for combo in &node.combos {
                let hero = combo.combo;
                let matchups = matchups(hero, opponents, reach);
                let total: f64 = matchups.iter().map(|&(_, w)| w).sum();
                if total == 0.0 {
                    assert_eq!((combo.ev, combo.equity), (None, None), "{what}: {hero}");
                    continue;
                }
                let average = |value: &dyn Fn(Combo) -> f64| {
                    matchups.iter().map(|&(o, w)| w * value(o)).sum::<f64>() / total
                };
                let ev = average(&|o| payoff(hero, o));
                let equity = average(&|o| share(&self.board, hero, o));
                let actual_ev = f64::from(combo.ev.unwrap());
                let actual_equity = f64::from(combo.equity.unwrap());
                assert_close(actual_ev, ev, 0.01, &format!("{what}: {hero} EV"));
                assert_close(
                    actual_equity,
                    equity,
                    1e-4,
                    &format!("{what}: {hero} 에퀴티"),
                );
            }
        };

        // 벳을 받은 IP.
        check(
            &self.ip_facing,
            &self.oop_first,
            &|o| oop[&o] * oop_first[&o][1],
            &|h, o| ip_facing[&h][1] * self.called(h, o),
        );
        // 벳을 받은 OOP.
        check(
            &self.oop_facing,
            &self.ip_after_check,
            &|o| ip[&o] * ip_after_check[&o][1],
            &|h, o| oop_facing[&h][1] * self.called(h, o),
        );
        // 체크를 받은 IP.
        check(
            &self.ip_after_check,
            &self.oop_first,
            &|o| oop[&o] * oop_first[&o][0],
            &|h, o| {
                let checked = share(&self.board, h, o) * POT;
                let bet = oop_facing[&o][0] * POT + oop_facing[&o][1] * self.called(h, o);
                ip_after_check[&h][0] * checked + ip_after_check[&h][1] * bet
            },
        );
        // 루트의 OOP.
        check(
            &self.oop_first,
            &self.ip_after_check,
            &|o| ip[&o],
            &|h, o| {
                let checked = ip_after_check[&o][0] * share(&self.board, h, o) * POT
                    + ip_after_check[&o][1] * oop_facing[&h][1] * self.called(h, o);
                let bet = ip_facing[&o][0] * POT + ip_facing[&o][1] * self.called(h, o);
                oop_first[&h][0] * checked + oop_first[&h][1] * bet
            },
        );
    }

    /// 두 플레이어가 상대의 평균 전략을 완벽히 공략했을 때의 EV를 콤보 쌍마다 따져 구한다.
    fn check_exploitability(&self, what: &str) {
        let oop_first = frequencies(&self.oop_first);
        let ip_after_check = frequencies(&self.ip_after_check);
        let ip_facing = frequencies(&self.ip_facing);
        let oop_facing = frequencies(&self.oop_facing);

        let (mut best, mut pairs) = (0.0, 0.0);
        for combo in &self.oop_first.combos {
            let (hero, weight) = (combo.combo, f64::from(combo.weight));
            let matchups = matchups(hero, &self.ip_after_check, |o| {
                let same = self.ip_after_check.combos.iter().find(|c| c.combo == o);
                f64::from(same.unwrap().weight)
            });
            let sum = |value: &dyn Fn(Combo) -> f64| {
                matchups.iter().map(|&(o, w)| w * value(o)).sum::<f64>()
            };
            let checked = sum(&|o| ip_after_check[&o][0] * share(&self.board, hero, o) * POT)
                + sum(&|o| ip_after_check[&o][1] * self.called(hero, o)).max(0.0);
            let bet = sum(&|o| ip_facing[&o][0] * POT + ip_facing[&o][1] * self.called(hero, o));
            best += weight * checked.max(bet);
            pairs += weight * sum(&|_| 1.0);
        }
        for combo in &self.ip_after_check.combos {
            let (hero, weight) = (combo.combo, f64::from(combo.weight));
            let matchups = matchups(hero, &self.oop_first, |o| {
                let same = self.oop_first.combos.iter().find(|c| c.combo == o);
                f64::from(same.unwrap().weight)
            });
            let sum = |value: &dyn Fn(Combo) -> f64| {
                matchups.iter().map(|&(o, w)| w * value(o)).sum::<f64>()
            };
            let facing = sum(&|o| oop_first[&o][1] * self.called(hero, o)).max(0.0);
            let checked = sum(&|o| oop_first[&o][0] * share(&self.board, hero, o) * POT);
            let bet = sum(&|o| {
                oop_first[&o][0]
                    * (oop_facing[&o][0] * POT + oop_facing[&o][1] * self.called(hero, o))
            });
            best += weight * (facing + checked.max(bet));
        }
        // 균형에서는 두 플레이어의 EV 합이 팟이다.
        let expected = (best / pairs / POT - 1.0) / 2.0;
        assert_close(self.solution.exploitability(), expected, 1e-5, what);
    }
}

#[test]
fn river_values_match_a_count_over_combo_pairs() {
    for (name, oop, ip) in RANGES {
        River::solve(oop, ip).check_ev_and_equity(name);
    }
}

#[test]
fn river_exploitability_matches_a_count_over_combo_pairs() {
    for (name, oop, ip) in RANGES {
        River::solve(oop, ip).check_exploitability(name);
    }
}

/// 모든 스트리트에서 체크만 하므로 EV는 에퀴티만큼의 팟이고, 에퀴티는 남은 카드를 모두 깔아
/// 직접 센 값이다.
#[test]
fn turn_and_river_cards_are_counted_for_different_ranges() {
    let check_only = BetTree {
        flop: Vec::new(),
        turn: Vec::new(),
        river: Vec::new(),
        ..BetTree::default()
    };
    let board = parse_cards("Ks8d5c").unwrap();
    for (name, oop, ip) in &RANGES[..2] {
        let solution = solve(&spot("Ks8d5c", oop, ip, check_only.clone(), 1)).unwrap();
        let oop = solution.root();
        let ip = solution.node_at("check").unwrap();
        for (node, opponents) in [(&oop, &ip), (&ip, &oop)] {
            for combo in &node.combos {
                let hero = combo.combo;
                let (mut won, mut total) = (0.0, 0.0);
                for (villain, weight) in matchups(hero, opponents, |o| {
                    let same = opponents.combos.iter().find(|c| c.combo == o);
                    f64::from(same.unwrap().weight)
                }) {
                    let dead: CardSet = board
                        .iter()
                        .copied()
                        .chain(hero.cards())
                        .chain(villain.cards())
                        .collect();
                    let deck: Vec<Card> = (0..52)
                        .filter_map(Card::from_index)
                        .filter(|&c| !dead.contains(c))
                        .collect();
                    for (i, &turn) in deck.iter().enumerate() {
                        for &river in &deck[i + 1..] {
                            let mut full = board.clone();
                            full.extend([turn, river]);
                            won += weight * share(&full, hero, villain);
                            total += weight;
                        }
                    }
                }
                let equity = won / total;
                let what = format!("{name}: {hero}");
                assert_close(f64::from(combo.equity.unwrap()), equity, 1e-4, &what);
                assert_close(f64::from(combo.ev.unwrap()), equity * POT, 0.01, &what);
            }
        }
    }
}
