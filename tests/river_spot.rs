//! 경계 1(스팟 풀이 공개 인터페이스)의 리버 스팟 테스트.

use gto_solver::{
    Action, BetSize, BetTree, Card, Combo, NodeStrategy, Player, Range, Solution, SpotConfig,
    evaluate, solve, solve_with_progress,
};

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

/// 공백으로 구분한 카드 목록.
fn cards(text: &str) -> Vec<Card> {
    text.split_whitespace().map(card).collect()
}

/// 공백으로 구분한 콤보 목록. 예: `AsKh 8h8d`.
fn combos(text: &str) -> Vec<Combo> {
    text.split_whitespace()
        .map(|combo| Combo::new(card(&combo[..2]), card(&combo[2..])).unwrap())
        .collect()
}

// 장난감 스팟의 보드와 콤보. 두 플레이어의 카드가 서로 겹치지 않아 공식 정답이 그대로 성립한다.
const TOY_BOARD: &str = "Qh Qd 8s 5c 2h";
const NUTS: &str = "8h8d 8h8c 8d8c";
const BLUFFS: &str = "7c6c 7d6d 7h6h 7s6s";
const BLUFF_CATCHERS: &str = "AcAd AcAh AcAs AdAh AdAs AhAs";

/// (팟 대비 벳 크기, 블러프 비율 b/(p+2b), 콜 빈도 p/(p+b))
const TOY_ANSWERS: [(f64, f64, f64); 4] = [
    (0.25, 1.0 / 6.0, 0.8),
    (0.5, 0.25, 2.0 / 3.0),
    (1.0, 1.0 / 3.0, 0.5),
    (2.0, 0.4, 1.0 / 3.0),
];

/// 리버 벳 크기가 `size` 하나뿐이고 레이즈가 없는 벳 트리.
fn one_bet(size: f64) -> BetTree {
    BetTree {
        river: vec![BetSize::Pot(size)],
        raise_cap: 0,
        ..BetTree::default()
    }
}

fn range(combos: &[Combo]) -> Range {
    combos.iter().copied().collect()
}

fn toy_spot(oop_range: Vec<Combo>, ip_range: Vec<Combo>, bet_size: f64) -> SpotConfig {
    SpotConfig {
        board: cards(TOY_BOARD),
        oop_range: range(&oop_range),
        ip_range: range(&ip_range),
        starting_pot: 100.0,
        effective_stack: 1000.0,
        previous_aggressor: None,
        bet_tree: one_bet(bet_size),
        target_exploitability: 0.0001,
        max_iterations: 2_000,
        threads: 0,
    }
}

fn polarized() -> Vec<Combo> {
    combos(&format!("{NUTS} {BLUFFS}"))
}

/// 주어진 콤보들이 한 액션을 고른 빈도의 합.
fn total(node: &NodeStrategy, combos: &[Combo], action: Action) -> f64 {
    combos
        .iter()
        .map(|&combo| f64::from(node.frequency(combo, action).unwrap()))
        .sum()
}

fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual}, 정답 {expected}"
    );
}

/// `bet`은 트리에 하나뿐인 벳 액션이다.
fn assert_toy_answer(
    betting: &NodeStrategy,
    facing_bet: &NodeStrategy,
    bet: Action,
    answer: (f64, f64, f64),
) {
    let (bet_size, bluff_ratio, call_frequency) = answer;
    let nut_bets = total(betting, &combos(NUTS), bet);
    let bluff_bets = total(betting, &combos(BLUFFS), bet);
    let catchers = combos(BLUFF_CATCHERS);
    let calls = total(facing_bet, &catchers, Action::Call);

    assert_close(
        bluff_bets / (bluff_bets + nut_bets),
        bluff_ratio,
        0.01,
        &format!("벳 {bet_size} 블러프 비율"),
    );
    assert_close(
        calls / catchers.len() as f64,
        call_frequency,
        0.01,
        &format!("벳 {bet_size} 콜 빈도"),
    );
}

#[test]
fn toy_spot_matches_formula_when_oop_bets() {
    for answer in TOY_ANSWERS {
        let spot = toy_spot(polarized(), combos(BLUFF_CATCHERS), answer.0);
        let solution = solve(&spot).unwrap();

        let root = solution.root();
        assert_eq!(root.player, Player::Oop);
        let bet = Action::Bet(answer.0);
        let facing_bet = solution.node(&[bet]).unwrap();
        assert_eq!(facing_bet.player, Player::Ip);
        assert_toy_answer(&root, &facing_bet, bet, answer);
    }
}

#[test]
fn toy_spot_matches_formula_when_ip_bets_after_check() {
    for answer in TOY_ANSWERS {
        let spot = toy_spot(combos(BLUFF_CATCHERS), polarized(), answer.0);
        let solution = solve(&spot).unwrap();

        let after_check = solution.node(&[Action::Check]).unwrap();
        let bet = Action::Bet(answer.0);
        let facing_bet = solution.node(&[Action::Check, bet]).unwrap();
        assert_toy_answer(&after_check, &facing_bet, bet, answer);
    }
}

/// 두 레인지가 카드를 많이 공유하고(블로커) 무승부도 나오는 스팟.
fn blocker_spot() -> SpotConfig {
    SpotConfig {
        board: cards("Ks Td 7h 4c 2s"),
        oop_range: "AsKh,AhKd:0.3,KdQd,TsTh,9s8s:0.5,7c7d,AsAd,QhJh:0.8,6s5s,AcQc"
            .parse()
            .unwrap(),
        ip_range: "AsKh,AhKd,KdQc:0.6,ThTc,8h8d:0.2,AsQs,JsJh,9s8s,6s5s:0.9,QhJh"
            .parse()
            .unwrap(),
        starting_pot: 100.0,
        effective_stack: 300.0,
        previous_aggressor: None,
        bet_tree: one_bet(0.75),
        target_exploitability: 0.0,
        max_iterations: 30,
        threads: 0,
    }
}

/// 콤보 쌍을 하나씩 모두 비교해 구한 exploitability(시작 팟 대비 비율).
///
/// 칩은 이 노드부터 새로 건 양과 따낸 팟으로 센다. 두 플레이어의 EV 합은 항상 시작 팟이므로,
/// best response 가치의 합이 시작 팟을 넘는 만큼의 절반이 한 플레이어가 평균적으로 잃는 양이다.
fn enumerated_exploitability(spot: &SpotConfig, solution: &Solution) -> f64 {
    let pot = spot.starting_pot;
    let [BetSize::Pot(size)] = spot.bet_tree.river[..] else {
        panic!("벳 크기가 하나인 트리만 비교한다");
    };
    let bet = pot * size;
    let rank = |combo: Combo| evaluate(spot.board.iter().copied().chain(combo.cards()).collect());
    let blocked = |a: Combo, b: Combo| a.overlaps(b.cards().into_iter().collect());
    // 각자 `matched`칩을 더 건 쇼다운에서 `hero`가 얻는 칩.
    let showdown = |hero: Combo, villain: Combo, matched: f64| match rank(hero).cmp(&rank(villain))
    {
        std::cmp::Ordering::Greater => pot + matched,
        std::cmp::Ordering::Equal => pot / 2.0,
        std::cmp::Ordering::Less => -matched,
    };
    let frequency = |path: &[Action], combo: Combo, action: Action| {
        let node = solution.node(path).unwrap();
        f64::from(node.frequency(combo, action).unwrap())
    };
    use Action::*;
    let bet_action = Bet(size);

    let (mut pairs, mut oop_value, mut ip_value) = (0.0, 0.0, 0.0);
    for (oop, oop_weight) in spot.oop_range.iter() {
        let (mut check_check, mut call_after_check, mut bet_value) = (0.0, 0.0, 0.0);
        for (ip, ip_weight) in spot.ip_range.iter().filter(|&(ip, _)| !blocked(oop, ip)) {
            let weight = f64::from(ip_weight);
            pairs += f64::from(oop_weight) * weight;
            check_check += weight * frequency(&[Check], ip, Check) * showdown(oop, ip, 0.0);
            call_after_check +=
                weight * frequency(&[Check], ip, bet_action) * showdown(oop, ip, bet);
            bet_value += weight
                * (frequency(&[bet_action], ip, Fold) * pot
                    + frequency(&[bet_action], ip, Call) * showdown(oop, ip, bet));
        }
        oop_value += f64::from(oop_weight)
            * f64::max(check_check + f64::max(call_after_check, 0.0), bet_value);
    }
    for (ip, ip_weight) in spot.ip_range.iter() {
        let (mut check_check, mut bet_value, mut call_value) = (0.0, 0.0, 0.0);
        for (oop, oop_weight) in spot.oop_range.iter().filter(|&(oop, _)| !blocked(oop, ip)) {
            let weight = f64::from(oop_weight);
            let check = weight * frequency(&[], oop, Check);
            check_check += check * showdown(ip, oop, 0.0);
            bet_value += check
                * (frequency(&[Check, bet_action], oop, Fold) * pot
                    + frequency(&[Check, bet_action], oop, Call) * showdown(ip, oop, bet));
            call_value += weight * frequency(&[], oop, bet_action) * showdown(ip, oop, bet);
        }
        ip_value +=
            f64::from(ip_weight) * (f64::max(check_check, bet_value) + f64::max(call_value, 0.0));
    }
    ((oop_value + ip_value) / pairs - pot) / 2.0 / pot
}

#[test]
fn exploitability_matches_pairwise_enumeration_with_blockers_and_ties() {
    // 수렴하기 전의 어설픈 전략부터 거의 수렴한 전략까지 모두 비교한다.
    for max_iterations in [1, 3, 30, 1000] {
        let spot = SpotConfig {
            max_iterations,
            ..blocker_spot()
        };
        let solution = solve(&spot).unwrap();
        assert_close(
            solution.exploitability(),
            enumerated_exploitability(&spot, &solution),
            1e-6,
            &format!("{max_iterations}회 반복 후 exploitability"),
        );
    }
}

#[test]
fn stops_early_once_target_exploitability_is_reached() {
    let spot = SpotConfig {
        target_exploitability: 0.002,
        max_iterations: 100_000,
        ..blocker_spot()
    };
    let solution = solve(&spot).unwrap();
    assert!(solution.exploitability() <= 0.002);
    assert!(solution.iterations() < 100_000);
}

#[test]
fn stops_at_max_iterations_when_target_is_not_reached() {
    let spot = SpotConfig {
        target_exploitability: 0.0,
        max_iterations: 37,
        ..blocker_spot()
    };
    let solution = solve(&spot).unwrap();
    assert_eq!(solution.iterations(), 37);
    assert!(solution.exploitability() > 0.0);
}

#[test]
fn default_target_exploitability_is_half_a_percent_of_the_pot() {
    let spot = SpotConfig {
        board: cards(TOY_BOARD),
        oop_range: range(&polarized()),
        ip_range: range(&combos(BLUFF_CATCHERS)),
        starting_pot: 100.0,
        effective_stack: 100.0,
        previous_aggressor: None,
        bet_tree: one_bet(1.0),
        ..SpotConfig::default()
    };
    assert_eq!(spot.target_exploitability, 0.005);
    assert!(solve(&spot).unwrap().exploitability() <= 0.005);
}

#[test]
fn combos_overlapping_the_board_are_dropped() {
    // Qh, 8s, 5c는 보드에 있으므로 뒤에 붙인 콤보는 나올 수 없다.
    let clean = toy_spot(polarized(), combos(BLUFF_CATCHERS), 1.0);
    let with_board_cards = toy_spot(
        combos(&format!("{NUTS} {BLUFFS} QhQs 8s7s")),
        combos(&format!("{BLUFF_CATCHERS} Ac5c")),
        1.0,
    );
    let expected = solve(&clean).unwrap();
    let actual = solve(&with_board_cards).unwrap();

    assert_eq!(actual.root(), expected.root());
    assert_eq!(
        actual.node(&[Action::Bet(1.0)]),
        expected.node(&[Action::Bet(1.0)])
    );
    assert_eq!(actual.exploitability(), expected.exploitability());
}

#[test]
fn bet_larger_than_the_effective_stack_becomes_all_in() {
    // 팟 100에 3배 벳이지만 유효 스택이 100이므로 팟 크기 벳과 정답이 같다.
    let spot = SpotConfig {
        effective_stack: 100.0,
        ..toy_spot(polarized(), combos(BLUFF_CATCHERS), 3.0)
    };
    let solution = solve(&spot).unwrap();
    let facing_bet = solution.node(&[Action::AllIn]).unwrap();
    let answer = (1.0, 1.0 / 3.0, 0.5);
    assert_toy_answer(&solution.root(), &facing_bet, Action::AllIn, answer);
}

#[test]
fn solving_the_same_spot_twice_gives_identical_results() {
    let (first, second) = (
        solve(&blocker_spot()).unwrap(),
        solve(&blocker_spot()).unwrap(),
    );
    for path in [
        &[][..],
        &[Action::Check],
        &[Action::Bet(0.75)],
        &[Action::Check, Action::Bet(0.75)],
    ] {
        assert_eq!(first.node(path).unwrap(), second.node(path).unwrap());
    }
    assert_eq!(first.exploitability(), second.exploitability());
    assert_eq!(first.iterations(), second.iterations());
}

#[test]
fn node_is_none_when_the_path_does_not_lead_to_a_decision() {
    let solution = solve(&blocker_spot()).unwrap();
    assert!(solution.node(&[Action::Call]).is_none());
    assert!(solution.node(&[Action::Bet(0.75), Action::Call]).is_none());
    assert!(
        solution
            .node(&[Action::Bet(0.75), Action::Call, Action::Check])
            .is_none()
    );
}

#[test]
fn progress_is_reported_periodically_until_the_final_result() {
    let spot = toy_spot(polarized(), combos(BLUFF_CATCHERS), 1.0);
    let mut reports = Vec::new();
    let solution = solve_with_progress(&spot, |iterations, exploitability| {
        reports.push((iterations, exploitability));
    })
    .unwrap();

    assert!(reports.len() > 1, "{reports:?}");
    assert!(reports.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(
        reports.last(),
        Some(&(solution.iterations(), solution.exploitability()))
    );
}
