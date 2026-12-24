//! 경계 1(스팟 풀이 공개 인터페이스)의 플랍 전체 풀이 테스트.

use std::time::{Duration, Instant};

use gto_solver::{
    BetSize, BetTree, Card, Combo, PathError, Player, Solution, SpotConfig, estimate, evaluate,
    parse_cards, solve,
};

/// 플랍에만 75% 벳이 있고 턴과 리버는 체크만 하는 팟 100, 유효 스택 500의 플랍 스팟.
fn flop_spot() -> SpotConfig {
    SpotConfig {
        board: parse_cards("Ks7d2c").unwrap(),
        oop_range: "AsKh,7h7s,QhJh:0.5,9s8s,AcAd".parse().unwrap(),
        ip_range: "KdQd,AhQh,8h8d:0.6,6c5c,2h2s".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 500.0,
        bet_tree: BetTree {
            flop: vec![BetSize::Pot(0.75)],
            turn: Vec::new(),
            river: Vec::new(),
            raise_cap: 0,
            donk_bet: true,
            ..BetTree::default()
        },
        max_iterations: 1,
        ..SpotConfig::default()
    }
}

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

#[test]
fn turn_and_river_cards_are_named_in_the_action_path() {
    let solution = solve(&flop_spot()).unwrap();

    for path in [
        "check/check/turn:3h/check/check/river:4s",
        // 리버 카드로 턴보다 인덱스가 앞선 카드도 올 수 있다.
        "check/bet75/call/turn:As/check/check/river:2d",
    ] {
        let node = solution.node_at(path).unwrap();
        assert_eq!(node.player, Player::Oop, "{path}");
        for dealt in path.split('/').filter_map(|step| step.split_once(':')) {
            assert!(
                node.combos
                    .iter()
                    .all(|c| !c.combo.cards().contains(&card(dealt.1))),
                "{path}에서 {}을(를) 든 콤보가 남아 있다",
                dealt.1
            );
        }
    }

    assert_eq!(
        solution.node_at("check/check"),
        Err(PathError::AwaitingCard {
            step: 2,
            street: "turn"
        })
    );
    assert_eq!(
        solution.node_at("check/check/river:3h"),
        Err(PathError::ExpectedCard {
            step: 3,
            street: "turn",
            found: "river:3h".to_string()
        })
    );
    // 턴에 깔린 카드는 리버에 다시 올 수 없다.
    assert_eq!(
        solution.node_at("check/check/turn:3h/check/check/river:3h"),
        Err(PathError::ExpectedCard {
            step: 6,
            street: "river",
            found: "river:3h".to_string()
        })
    );
}

/// 상대 콤보와, 지금 노드까지 그 콤보가 올 확률.
type Villains = Vec<(Combo, f64)>;

/// [`flop_spot`]의 best response를 상대 콤보를 하나씩, 런아웃을 하나씩 비교해 구한다. 턴과
/// 리버는 체크뿐이라 플랍에서 콜하거나 체크하면 남은 두 장을 깔고 바로 쇼다운한다. 칩은 새로
/// 건 양과 따낸 팟으로 센다.
struct Enumeration<'a> {
    spot: &'a SpotConfig,
    solution: &'a Solution,
}

impl Enumeration<'_> {
    /// `from`의 플레이어가 `path`에서 `action`을 고른 뒤의 확률.
    fn after(&self, from: &Villains, path: &str, action: &str) -> Villains {
        let node = self.solution.node_at(path).unwrap();
        let index = node
            .actions
            .iter()
            .position(|a| a.to_string() == action)
            .unwrap();
        from.iter()
            .filter_map(|&(villain, reach)| {
                let combo = node.combos.iter().find(|c| c.combo == villain)?;
                Some((villain, reach * f64::from(combo.frequencies[index])))
            })
            .collect()
    }

    /// 각자 `matched`씩 건 뒤의 쇼다운. 남은 두 장의 모든 조합에 대한 평균이다.
    fn showdown(&self, hero: Combo, villains: &Villains, matched: f64) -> f64 {
        let pot = self.spot.starting_pot;
        villains
            .iter()
            .map(|&(villain, reach)| {
                let used: Vec<Card> = self
                    .spot
                    .board
                    .iter()
                    .copied()
                    .chain(hero.cards())
                    .chain(villain.cards())
                    .collect();
                let rest: Vec<Card> = (0..52)
                    .filter_map(Card::from_index)
                    .filter(|card| !used.contains(card))
                    .collect();
                let (mut sum, mut runouts) = (0.0, 0.0);
                for (i, &turn) in rest.iter().enumerate() {
                    for &river in &rest[i + 1..] {
                        let rank = |combo: Combo| {
                            let board = self.spot.board.iter().copied();
                            evaluate(board.chain([turn, river]).chain(combo.cards()).collect())
                        };
                        sum += match rank(hero).cmp(&rank(villain)) {
                            std::cmp::Ordering::Greater => pot + matched,
                            std::cmp::Ordering::Equal => pot / 2.0,
                            std::cmp::Ordering::Less => -matched,
                        };
                        runouts += 1.0;
                    }
                }
                reach * sum / runouts
            })
            .sum()
    }

    /// `villains`를 상대로 `hero`가 얻는 최대 가치.
    fn best_response(&self, hero: Combo, hero_is_oop: bool, villains: &Villains) -> f64 {
        let pot = self.spot.starting_pot;
        let stack = self.spot.effective_stack;
        let (bet, name) = if stack - 0.75 * pot <= 0.12 * 1.75 * pot {
            (stack, "allin")
        } else {
            (0.75 * pot, "bet75")
        };
        let total = |villains: &Villains| villains.iter().map(|v| v.1).sum::<f64>();
        // `path`에서 벳을 받은 상대의 응답.
        let hero_bets = |villains: &Villains, path: &str| {
            total(&self.after(villains, path, "fold")) * pot
                + self.showdown(hero, &self.after(villains, path, "call"), bet)
        };
        // 상대의 벳을 받은 `hero`의 응답. 폴드하면 새로 잃는 칩이 없다.
        let hero_faces = |villains: &Villains| self.showdown(hero, villains, bet).max(0.0);

        if hero_is_oop {
            let ip_checks = self.after(villains, "check", "check");
            let ip_bets = self.after(villains, "check", name);
            let check = self.showdown(hero, &ip_checks, 0.0) + hero_faces(&ip_bets);
            check.max(hero_bets(villains, name))
        } else {
            let oop_checks = self.after(villains, "", "check");
            let oop_bets = self.after(villains, "", name);
            let check = self.showdown(hero, &oop_checks, 0.0);
            let bet_value = hero_bets(&oop_checks, &format!("check/{name}"));
            check.max(bet_value) + hero_faces(&oop_bets)
        }
    }

    /// 시작 팟 대비 exploitability.
    fn exploitability(&self) -> f64 {
        let (mut pairs, mut value) = (0.0, 0.0);
        for (hero_is_oop, hero_range, villain_range) in [
            (true, &self.spot.oop_range, &self.spot.ip_range),
            (false, &self.spot.ip_range, &self.spot.oop_range),
        ] {
            for (hero, weight) in hero_range.iter() {
                if self.spot.board.iter().any(|c| hero.cards().contains(c)) {
                    continue;
                }
                let villains: Villains = villain_range
                    .iter()
                    .filter(|(v, _)| !v.overlaps(hero.cards().into_iter().collect()))
                    .map(|(v, w)| (v, f64::from(w)))
                    .collect();
                if hero_is_oop {
                    pairs += f64::from(weight) * villains.iter().map(|v| v.1).sum::<f64>();
                }
                value += f64::from(weight) * self.best_response(hero, hero_is_oop, &villains);
            }
        }
        let pot = self.spot.starting_pot;
        (value / pairs - pot) / 2.0 / pot
    }
}

#[test]
fn exploitability_matches_pairwise_enumeration_over_every_turn_and_river() {
    // 스택 50은 플랍 벳이 바로 올인이다.
    for (effective_stack, max_iterations) in [(50.0, 20), (500.0, 1), (500.0, 20)] {
        let spot = SpotConfig {
            effective_stack,
            max_iterations,
            target_exploitability: 0.0,
            ..flop_spot()
        };
        let solution = solve(&spot).unwrap();
        let expected = Enumeration {
            spot: &spot,
            solution: &solution,
        }
        .exploitability();
        assert!(
            (solution.exploitability() - expected).abs() < 1e-6,
            "스택 {effective_stack}, {max_iterations}회: {} != {expected}",
            solution.exploitability()
        );
    }
}

#[test]
fn flop_spot_converges_to_the_target_exploitability() {
    // 스택 50은 플랍 벳이 바로 올인이라 콜 뒤 턴과 리버에 결정이 없다.
    for effective_stack in [50.0, 500.0] {
        let spot = SpotConfig {
            effective_stack,
            target_exploitability: 0.005,
            max_iterations: 1_000,
            ..flop_spot()
        };
        let solution = solve(&spot).unwrap();
        assert!(solution.exploitability() <= 0.005, "스택 {effective_stack}");
        assert!(solution.iterations() < 1_000, "스택 {effective_stack}");
    }
}

/// 콤보가 하나뿐인 OOP 레인지는 턴이나 리버에 그 카드가 깔리면 통째로 사라진다.
#[test]
fn a_dealt_card_may_block_a_whole_range() {
    let spot = SpotConfig {
        oop_range: "AsQh".parse().unwrap(),
        ip_range: "JsJd,8h8d".parse().unwrap(),
        max_iterations: 20,
        target_exploitability: 0.0,
        ..flop_spot()
    };
    let solution = solve(&spot).unwrap();
    let expected = Enumeration {
        spot: &spot,
        solution: &solution,
    }
    .exploitability();
    assert!((solution.exploitability() - expected).abs() < 1e-6);
    for path in [
        "check/check/turn:As",
        "check/check/turn:3h/check/check/river:As",
    ] {
        assert!(solution.node_at(path).unwrap().combos.is_empty(), "{path}");
    }
}

#[test]
fn result_reports_solve_time_and_peak_memory() {
    let spot = SpotConfig {
        max_iterations: 20,
        target_exploitability: 0.0,
        ..flop_spot()
    };
    let started = Instant::now();
    let solution = solve(&spot).unwrap();
    let wall = started.elapsed();

    assert!(solution.iteration_time() > Duration::ZERO);
    // 총 시간에는 반복 말고도 트리 생성과 exploitability 계산이 들어간다.
    assert!(solution.iteration_time() * solution.iterations() < solution.solve_time());
    assert!(solution.solve_time() <= wall);
    // 프로세스 전체의 최대치라 이 풀이의 트리보다 작을 수 없다.
    let tree = estimate(&spot).unwrap().memory_bytes;
    assert!(solution.peak_memory_bytes().unwrap() > tree / 2);
}

#[test]
fn each_street_uses_its_own_bet_sizes_and_remembers_the_aggressor() {
    let spot = SpotConfig {
        bet_tree: BetTree {
            turn: vec![BetSize::Pot(1.0)],
            donk_bet: false,
            ..flop_spot().bet_tree
        },
        ..flop_spot()
    };
    let solution = solve(&spot).unwrap();
    let actions = |path: &str| -> Vec<String> {
        let node = solution.node_at(path).unwrap();
        node.actions.iter().map(ToString::to_string).collect()
    };

    assert_eq!(actions(""), ["check", "bet75"]);
    assert_eq!(actions("check/check/turn:3h"), ["check", "bet100"]);
    // 플랍에서 IP가 벳했으므로 OOP는 턴에 먼저 벳할 수 없다.
    assert_eq!(actions("check/bet75/call/turn:3h"), ["check"]);
    assert_eq!(
        actions("check/bet75/call/turn:3h/check"),
        ["check", "bet100"]
    );
    // OOP가 벳하고 콜을 받았으면 OOP가 턴에도 먼저 벳할 수 있다.
    assert_eq!(actions("bet75/call/turn:3h"), ["check", "bet100"]);
}

#[test]
fn a_path_past_an_all_in_call_says_the_hand_is_over() {
    let spot = SpotConfig {
        effective_stack: 50.0,
        ..flop_spot()
    };
    let solution = solve(&spot).unwrap();

    // 카드는 더 깔리지만 결정할 것이 없으므로 카드를 더 적으라고 안내하지 않는다.
    for (path, step) in [("allin/call", 2), ("allin/call/turn:3h", 3)] {
        assert_eq!(
            solution.node_at(path),
            Err(PathError::HandOver { step }),
            "{path}"
        );
    }
}
