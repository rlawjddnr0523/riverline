//! 경계 1(스팟 풀이 공개 인터페이스)의 진행 상황 알림 테스트.

use gto_solver::{
    BetSize, BetTree, FirstChoice, Player, Progress, SpotConfig, parse_cards, solve_observed,
};

/// 앞 스트리트에서 IP가 공격해 OOP는 체크만 할 수 있는 플랍 스팟.
fn spot() -> SpotConfig {
    SpotConfig {
        board: parse_cards("Ks7d2c").unwrap(),
        oop_range: "AsKh,7h7s,QhJh:0.5,9s8s,AcAd".parse().unwrap(),
        ip_range: "KdQd,AhQh,8h8d:0.6,6c5c,2h2s".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 500.0,
        previous_aggressor: Some(Player::Ip),
        bet_tree: BetTree {
            flop: vec![BetSize::Pot(0.75)],
            turn: Vec::new(),
            river: Vec::new(),
            raise_cap: 0,
            ..BetTree::default()
        },
        target_exploitability: 0.0,
        max_iterations: 20,
        ..SpotConfig::default()
    }
}

#[test]
fn every_iteration_and_the_first_real_choice_are_reported() {
    let mut iterated = Vec::new();
    let mut last: Option<FirstChoice> = None;
    let solution = solve_observed(&spot(), |event| match event {
        Progress::Iterated { iterations } => iterated.push(iterations),
        Progress::Checked { first_choice, .. } => last = Some(first_choice.clone()),
    })
    .unwrap();

    assert_eq!(iterated, (1..=20).collect::<Vec<_>>());
    let choice = last.unwrap();
    let node = solution.node_at("check").unwrap();
    assert_eq!(choice.player, Player::Ip);
    assert_eq!(choice.actions, node.actions);
    assert_eq!(choice.average_frequencies, node.average_frequencies);
    let combos: Vec<_> = node
        .combos
        .into_iter()
        .map(|c| (c.combo, c.frequencies))
        .collect();
    assert_eq!(choice.combos, combos);
}
