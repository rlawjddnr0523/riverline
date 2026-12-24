//! 경계 1(스팟 풀이 공개 인터페이스)의 턴 서브게임 테스트.

use gto_solver::{
    Action, BetSize, BetTree, Card, Combo, PathError, Player, Solution, SpotConfig, evaluate,
    parse_cards, solve,
};

/// 팟 100에 유효 스택 300인 턴 스팟.
fn turn_spot() -> SpotConfig {
    SpotConfig {
        board: parse_cards("KsTd7h4c").unwrap(),
        oop_range: "AA,76s".parse().unwrap(),
        ip_range: "QQ,AKo".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 300.0,
        max_iterations: 1,
        ..SpotConfig::default()
    }
}

#[test]
fn every_river_card_can_be_queried_after_the_turn_betting() {
    let spot = turn_spot();
    let solution = solve(&spot).unwrap();

    let mut rivers = 0;
    for index in 0..52 {
        let river = Card::from_index(index).unwrap();
        if spot.board.contains(&river) {
            continue;
        }
        let node = solution
            .node_at(&format!("check/check/river:{river}"))
            .unwrap();
        assert!(
            node.combos
                .iter()
                .all(|c| !c.combo.cards().contains(&river)),
            "{river}을(를) 든 콤보가 남아 있다"
        );
        rivers += 1;
    }
    assert_eq!(rivers, 48);
}

/// `path`에 있는 노드의 액션 이름들.
fn actions(solution: &Solution, path: &str) -> Vec<String> {
    solution
        .node_at(path)
        .unwrap()
        .actions
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// IP가 플랍에서 마지막으로 벳한 턴 스팟.
fn after_ip_aggression(donk_bet: bool) -> Solution {
    let spot = SpotConfig {
        effective_stack: 1000.0,
        previous_aggressor: Some(Player::Ip),
        bet_tree: BetTree {
            donk_bet,
            ..BetTree::default()
        },
        ..turn_spot()
    };
    solve(&spot).unwrap()
}

const TURN_BETS: [&str; 3] = ["check", "bet50", "bet100"];
const RIVER_BETS: [&str; 4] = ["check", "bet50", "bet100", "allin"];

#[test]
fn oop_cannot_donk_bet_into_the_previous_aggressor_by_default() {
    let solution = after_ip_aggression(false);
    assert_eq!(actions(&solution, ""), ["check"]);
    assert_eq!(actions(&solution, "check"), TURN_BETS);
    // 턴에서 IP의 벳을 콜했으면 리버에서도 IP가 공격자다.
    assert_eq!(actions(&solution, "check/bet50/call/river:2s"), ["check"]);
    // 체크레이즈는 동크 벳이 아니고, IP가 콜하면 공격자는 OOP다.
    assert_eq!(
        actions(&solution, "check/bet50"),
        ["fold", "call", "raise3"]
    );
    assert_eq!(
        actions(&solution, "check/bet50/raise3/call/river:2s"),
        RIVER_BETS
    );
    // 턴이 체크로 끝나면 공격자가 없다.
    assert_eq!(actions(&solution, "check/check/river:2s"), RIVER_BETS);
}

#[test]
fn enabling_donk_bets_gives_oop_the_bet_options() {
    let solution = after_ip_aggression(true);
    assert_eq!(actions(&solution, ""), TURN_BETS);
    assert_eq!(actions(&solution, "check/bet50/call/river:2s"), RIVER_BETS);
}

#[test]
fn oop_may_bet_first_when_no_previous_aggressor_is_given() {
    let solution = solve(&turn_spot()).unwrap();
    assert_eq!(actions(&solution, ""), TURN_BETS);
    // OOP가 턴에 벳해 콜을 받았으면 리버에서도 먼저 벳할 수 있다.
    assert_eq!(actions(&solution, "bet50/call/river:2s"), RIVER_BETS);
}

#[test]
fn only_cards_are_dealt_after_both_players_are_all_in() {
    let spot = SpotConfig {
        effective_stack: 40.0,
        ..turn_spot()
    };
    let solution = solve(&spot).unwrap();

    assert_eq!(actions(&solution, "allin"), ["fold", "call"]);
    for (path, step) in [("allin/call/river:2s", 3), ("check/allin/call/river:2s", 4)] {
        assert_eq!(
            solution.node_at(path),
            Err(PathError::HandOver { step }),
            "{path}"
        );
    }
    // 올인하지 않았으면 리버에 결정 노드가 있다.
    assert_eq!(
        actions(&solution, "check/check/river:2s"),
        ["check", "allin"]
    );
}

#[test]
fn pot_and_stack_carry_over_from_a_raised_turn() {
    let solution = solve(&turn_spot()).unwrap();
    // 150칩씩 걸면 팟 400에 150이 남아, 리버의 50% 벳(200)부터는 모두 올인이다.
    assert_eq!(
        actions(&solution, "check/bet50/raise3/call/river:2s"),
        ["check", "allin"]
    );
}

#[test]
fn path_errors_point_at_the_river_card_step() {
    let solution = solve(&turn_spot()).unwrap();

    assert_eq!(
        solution.node_at("check/check"),
        Err(PathError::AwaitingCard {
            step: 2,
            street: "river"
        })
    );
    // 행동, 보드에 있는 카드, 잘못된 표기는 모두 카드 자리에 올 수 없다.
    for found in ["check", "river:Ks", "river:Xx", "2s"] {
        assert_eq!(
            solution.node_at(&format!("check/check/{found}")),
            Err(PathError::ExpectedCard {
                step: 3,
                street: "river",
                found: found.to_string()
            })
        );
    }
    // 카드가 깔리기 전에는 카드를 적을 수 없다.
    assert!(matches!(
        solution.node_at("river:2s"),
        Err(PathError::UnknownAction { step: 1, .. })
    ));
    assert!(solution.node(&[Action::Check, Action::Check]).is_none());
}

/// 두 레인지가 카드를 많이 공유하고 리버에 따라 승패가 뒤집히는 턴 스팟. 턴과 리버 모두
/// 벳 크기가 하나이고 레이즈가 없다.
fn blocker_spot() -> SpotConfig {
    SpotConfig {
        board: parse_cards("KsTd7h4c").unwrap(),
        oop_range: "AsKh,AhKd:0.3,KdQd,TsTh,9s8s:0.5,AsAd,QhJh:0.8,6s5s"
            .parse()
            .unwrap(),
        ip_range: "AsKh,KdQc:0.6,ThTc,8h8d:0.2,AsQs,JsJh,9s8s,6h5h:0.9"
            .parse()
            .unwrap(),
        starting_pot: 100.0,
        effective_stack: 500.0,
        bet_tree: BetTree {
            turn: vec![BetSize::Pot(0.75)],
            river: vec![BetSize::Pot(0.75)],
            raise_cap: 0,
            donk_bet: true,
            ..BetTree::default()
        },
        target_exploitability: 0.0,
        max_iterations: 30,
        ..SpotConfig::default()
    }
}

/// [`blocker_spot`]의 best response를 상대 콤보를 하나씩 비교해 구한다. 칩은 턴 시작부터 새로
/// 건 양과 따낸 팟으로 센다.
struct Enumeration<'a> {
    spot: &'a SpotConfig,
    solution: &'a Solution,
}

/// 상대 콤보와, 지금 노드까지 그 콤보가 올 확률.
type Villains = Vec<(Combo, f64)>;

impl Enumeration<'_> {
    /// 팟 대비 75% 벳 하나뿐인 스트리트의 첫 행동부터, `hero_first`면 `hero`가 OOP다.
    /// `matched`는 이전 스트리트에서 각자 건 칩이다.
    fn street(
        &self,
        hero: Combo,
        hero_is_oop: bool,
        villains: &Villains,
        path: &str,
        river: Option<Card>,
        matched: f64,
    ) -> f64 {
        let pot = self.spot.starting_pot + 2.0 * matched;
        // 남는 칩이 팟의 12% 이하이면 올인이다.
        let left = self.spot.effective_stack - matched;
        let (bet, name) = if left - 0.75 * pot <= 0.12 * (pot + 0.75 * pot) {
            (left, "allin")
        } else {
            (0.75 * pot, "bet75")
        };
        let step = |action: &str| format!("{path}{action}/");
        // 콜하거나 체크로 스트리트를 마친 뒤.
        let close = |villains: &Villains, path: &str, matched: f64| match river {
            Some(river) => self.showdown(hero, villains, river, matched),
            None => self.deal(hero, hero_is_oop, villains, path, matched),
        };
        // `from`의 상대가 `path`에서 `action`을 고른 뒤의 확률.
        let after = |from: &Villains, path: &str, action: &str| -> Villains {
            let node = self.solution.node_at(path.trim_end_matches('/')).unwrap();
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
        };
        let total = |villains: &Villains| villains.iter().map(|v| v.1).sum::<f64>();
        // 벳을 받은 상대의 응답. `bettor_path`는 벳한 직후의 경로다.
        let hero_bets = |villains: &Villains, bettor_path: &str| {
            let folds = after(villains, bettor_path, "fold");
            let calls = after(villains, bettor_path, "call");
            total(&folds) * (pot - matched)
                + close(&calls, &format!("{bettor_path}call/"), matched + bet)
        };
        // 상대의 벳을 받은 `hero`의 응답. 폴드하면 이전 스트리트에 건 칩을 잃는다.
        let hero_faces = |villains: &Villains, facing_path: &str| {
            let fold = -matched * total(villains);
            let call = close(villains, &format!("{facing_path}call/"), matched + bet);
            fold.max(call)
        };

        if hero_is_oop {
            let check_path = step("check");
            let ip_checks = after(villains, &check_path, "check");
            let ip_bets = after(villains, &check_path, name);
            let check = close(&ip_checks, &step("check/check"), matched)
                + hero_faces(&ip_bets, &step(&format!("check/{name}")));
            check.max(hero_bets(villains, &step(name)))
        } else {
            let oop_checks = after(villains, path, "check");
            let oop_bets = after(villains, path, name);
            let check = close(&oop_checks, &step("check/check"), matched);
            // OOP가 체크한 콤보만 IP의 벳을 받는다.
            let bet_value = hero_bets(&oop_checks, &step(&format!("check/{name}")));
            check.max(bet_value) + hero_faces(&oop_bets, &step(name))
        }
    }

    /// 리버 카드 44장에 걸친 평균.
    fn deal(
        &self,
        hero: Combo,
        hero_is_oop: bool,
        villains: &Villains,
        path: &str,
        matched: f64,
    ) -> f64 {
        let mut sum = 0.0;
        for index in 0..52 {
            let river = Card::from_index(index).unwrap();
            if self.spot.board.contains(&river) || hero.cards().contains(&river) {
                continue;
            }
            let live: Villains = villains
                .iter()
                .filter(|(villain, _)| !villain.cards().contains(&river))
                .map(|&(villain, reach)| (villain, reach / 44.0))
                .collect();
            sum += if matched < self.spot.effective_stack {
                self.street(
                    hero,
                    hero_is_oop,
                    &live,
                    &format!("{path}river:{river}/"),
                    Some(river),
                    matched,
                )
            } else {
                // 올인했으면 리버에 결정 없이 바로 쇼다운한다.
                self.showdown(hero, &live, river, matched)
            };
        }
        sum
    }

    fn showdown(&self, hero: Combo, villains: &Villains, river: Card, matched: f64) -> f64 {
        let rank = |combo: Combo| {
            let board = self.spot.board.iter().copied();
            evaluate(board.chain([river]).chain(combo.cards()).collect())
        };
        let pot = self.spot.starting_pot;
        villains
            .iter()
            .map(|&(villain, reach)| {
                reach
                    * match rank(hero).cmp(&rank(villain)) {
                        std::cmp::Ordering::Greater => pot + matched,
                        std::cmp::Ordering::Equal => pot / 2.0,
                        std::cmp::Ordering::Less => -matched,
                    }
            })
            .sum()
    }

    /// 시작 팟 대비 exploitability.
    fn exploitability(&self) -> f64 {
        let (mut pairs, mut value) = (0.0, 0.0);
        for (hero_is_oop, hero_range, villain_range) in [
            (true, &self.spot.oop_range, &self.spot.ip_range),
            (false, &self.spot.ip_range, &self.spot.oop_range),
        ] {
            for (hero, weight) in hero_range.iter() {
                let villains: Villains = villain_range
                    .iter()
                    .filter(|(v, _)| !v.overlaps(hero.cards().into_iter().collect()))
                    .map(|(v, w)| (v, f64::from(w)))
                    .collect();
                if hero_is_oop {
                    pairs += f64::from(weight) * villains.iter().map(|v| v.1).sum::<f64>();
                }
                value +=
                    f64::from(weight) * self.street(hero, hero_is_oop, &villains, "", None, 0.0);
            }
        }
        let pot = self.spot.starting_pot;
        (value / pairs - pot) / 2.0 / pot
    }
}

#[test]
fn exploitability_matches_pairwise_enumeration_over_every_river() {
    // 스택 60은 턴 벳이 바로 올인, 200은 턴 콜 뒤 리버 벳이 올인, 500은 올인이 없다.
    for (effective_stack, max_iterations) in [(60.0, 30), (200.0, 30), (500.0, 1), (500.0, 30)] {
        let spot = SpotConfig {
            effective_stack,
            max_iterations,
            ..blocker_spot()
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
fn turn_spot_converges_to_the_target_exploitability() {
    // 스택 60은 턴 벳이 바로 올인이라 콜 뒤 리버에 결정이 없고, 200은 리버 벳이 올인이다.
    for effective_stack in [60.0, 200.0, 500.0] {
        let spot = SpotConfig {
            effective_stack,
            target_exploitability: 0.005,
            max_iterations: 2_000,
            ..blocker_spot()
        };
        let solution = solve(&spot).unwrap();
        assert!(solution.exploitability() <= 0.005, "스택 {effective_stack}");
        assert!(solution.iterations() < 2_000, "스택 {effective_stack}");
    }
}

/// 콤보가 하나뿐인 OOP 레인지는 리버에 그 카드가 깔리면 통째로 사라진다.
#[test]
fn a_river_card_may_block_a_whole_range() {
    let spot = SpotConfig {
        oop_range: "AsQd".parse().unwrap(),
        ip_range: "JsJd,8h8d".parse().unwrap(),
        ..blocker_spot()
    };
    let solution = solve(&spot).unwrap();
    let expected = Enumeration {
        spot: &spot,
        solution: &solution,
    }
    .exploitability();
    assert!((solution.exploitability() - expected).abs() < 1e-6);

    let blocked = solution.node_at("check/check/river:As").unwrap();
    assert!(blocked.combos.is_empty());
    assert_eq!(blocked.average_frequencies, [0.0, 0.0]);
    // 맞붙을 상대가 없으므로 IP의 EV와 에퀴티도 정해지지 않는다.
    let alone = solution.node_at("check/check/river:As/check").unwrap();
    assert_eq!(alone.combos.len(), 2);
    for combo in &alone.combos {
        assert_eq!((combo.ev, combo.equity), (None, None));
    }
}
