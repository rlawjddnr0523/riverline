//! 경계 1(스팟 풀이 공개 인터페이스)의 진행 상황 알림 테스트.

use std::ops::ControlFlow;

use gto_solver::{
    BetSize, BetTree, FirstChoice, Player, Progress, SpotConfig, parse_cards, solve,
    solve_observed, solve_until,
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

/// 도중에 멈춘 답은 처음부터 그만큼만 푼 답과 같다.
#[test]
fn a_stopped_solve_keeps_what_it_has() {
    // 반복을 마쳤을 때 멈추면 exploitability를 한 번 계산하고, 계산을 받았을 때 멈추면 바로 끝난다.
    for (at_check, stop_at) in [(false, 13), (true, 10)] {
        let mut checks = Vec::new();
        let stopped = solve_until(&spot(), |event| {
            let (is_check, done) = match event {
                Progress::Iterated { iterations } => (false, iterations),
                Progress::Checked { iterations, .. } => {
                    checks.push(iterations);
                    (true, iterations)
                }
            };
            if is_check == at_check && done == stop_at {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap();
        assert_eq!(stopped.iterations(), stop_at);
        assert_eq!(checks.last(), Some(&stop_at));

        let short = solve(&SpotConfig {
            max_iterations: stop_at,
            ..spot()
        })
        .unwrap();
        assert_eq!(stopped.exploitability(), short.exploitability());
        assert_eq!(stopped.node_at("check"), short.node_at("check"));
    }
}

/// 멈췄다가 이어서 풀어도 처음부터 한 번에 푼 것과 답이 같다.
#[test]
fn a_resumed_solve_matches_an_unbroken_one() {
    let unbroken = solve(&spot()).unwrap();
    let mut resumed = solve_until(&spot(), |event| match event {
        Progress::Iterated { iterations: 7 } => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .unwrap();
    assert_eq!(resumed.iterations(), 7);

    let mut iterated = Vec::new();
    resumed.resume(0.0, 20, |event| {
        if let Progress::Iterated { iterations } = event {
            iterated.push(iterations);
        }
        ControlFlow::Continue(())
    });
    assert_eq!(iterated, (8..=20).collect::<Vec<_>>());
    assert_eq!(resumed.exploitability(), unbroken.exploitability());
    for path in ["check", "check/bet75", "check/check/turn:3h"] {
        assert_eq!(resumed.node_at(path), unbroken.node_at(path), "{path}");
    }
}

/// 이미 목표에 닿았거나 최대 반복 횟수를 돌았으면 그대로 둔다. 목표를 낮추면 더 푼다.
#[test]
fn resuming_stops_at_the_new_target() {
    let mut solution = solve(&spot()).unwrap();
    let reached = solution.exploitability();
    let mut ignore = |_: Progress<'_>| ControlFlow::Continue(());
    solution.resume(reached, 1_000, &mut ignore);
    solution.resume(0.0, 20, &mut ignore);
    assert_eq!(solution.iterations(), 20);

    solution.resume(reached / 4.0, 10_000, &mut ignore);
    assert!(solution.exploitability() <= reached / 4.0);
    assert!(solution.iterations() < 10_000);
}
