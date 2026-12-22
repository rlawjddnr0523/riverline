//! 경계 1(스팟 풀이 공개 인터페이스)로 확인하는 벳 트리 규칙과 액션 경로 조회.

use gto_solver::{Action, BetTree, PathError, Solution, SpotConfig, solve};

/// 팟 100에 유효 스택 `stack`인 리버 스팟. 트리 모양만 보므로 한 번만 반복한다.
fn spot(stack: f64, bet_tree: BetTree) -> SpotConfig {
    SpotConfig {
        board: ["Ks", "Td", "7h", "4c", "2s"]
            .map(|card| card.parse().unwrap())
            .to_vec(),
        oop_range: "AA,76s".parse().unwrap(),
        ip_range: "QQ,AKo".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: stack,
        bet_tree,
        max_iterations: 1,
        ..SpotConfig::default()
    }
}

fn solved(stack: f64, bet_tree: BetTree) -> Solution {
    solve(&spot(stack, bet_tree)).unwrap()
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

#[test]
fn default_river_bets_are_half_pot_pot_and_all_in() {
    let solution = solved(1000.0, BetTree::default());
    let opening = ["check", "bet50", "bet100", "allin"];
    assert_eq!(actions(&solution, ""), opening);
    assert_eq!(actions(&solution, "check"), opening);
}

#[test]
fn default_allows_one_raise_to_three_times_the_bet() {
    let solution = solved(1000.0, BetTree::default());
    let facing = ["fold", "call", "raise3"];
    assert_eq!(actions(&solution, "bet50"), facing);
    assert_eq!(actions(&solution, "check/bet100"), facing);
    assert_eq!(actions(&solution, "bet50/raise3"), ["fold", "call"]);
}

#[test]
fn raise_sizes_and_cap_are_configurable() {
    let tree = BetTree {
        raise_sizes: vec![2.5, 4.0],
        raise_cap: 2,
        ..BetTree::default()
    };
    let solution = solved(10_000.0, tree);
    let facing = ["fold", "call", "raise2.5", "raise4"];
    assert_eq!(actions(&solution, "bet50"), facing);
    assert_eq!(actions(&solution, "bet50/raise4"), facing);
    assert_eq!(
        actions(&solution, "bet50/raise4/raise2.5"),
        ["fold", "call"]
    );

    let no_raise = BetTree {
        raise_cap: 0,
        ..BetTree::default()
    };
    assert_eq!(
        actions(&solved(1000.0, no_raise), "bet50"),
        ["fold", "call"]
    );
}

#[test]
fn nothing_but_fold_or_call_faces_an_all_in() {
    let solution = solved(1000.0, BetTree::default());
    assert_eq!(actions(&solution, "allin"), ["fold", "call"]);
}

#[test]
fn a_raise_beyond_the_stack_is_all_in() {
    // 벳 100의 3배는 300이라 스택 250을 넘는다.
    let solution = solved(250.0, BetTree::default());
    assert_eq!(actions(&solution, "bet100"), ["fold", "call", "allin"]);
    assert_eq!(actions(&solution, "bet100/allin"), ["fold", "call"]);
}

#[test]
fn a_bet_leaving_at_most_12_percent_of_the_pot_becomes_all_in() {
    // 팟 100에 100을 벳하면 팟은 200이고 그 12%는 24다.
    let at_threshold = solved(124.0, BetTree::default());
    assert_eq!(actions(&at_threshold, ""), ["check", "bet50", "allin"]);
    let above = solved(125.0, BetTree::default());
    assert_eq!(actions(&above, ""), ["check", "bet50", "bet100", "allin"]);
}

#[test]
fn a_raise_leaving_at_most_12_percent_of_the_pot_becomes_all_in() {
    // 벳 50을 150으로 레이즈하면 팟은 100 + 50 + 150 = 300이고 그 12%는 36이다.
    assert_eq!(
        actions(&solved(186.0, BetTree::default()), "bet50"),
        ["fold", "call", "allin"]
    );
    assert_eq!(
        actions(&solved(187.0, BetTree::default()), "bet50"),
        ["fold", "call", "raise3"]
    );
}

#[test]
fn all_in_threshold_is_configurable() {
    let tree = BetTree {
        all_in_threshold: 0.0,
        ..BetTree::default()
    };
    let solution = solved(101.0, tree);
    assert_eq!(
        actions(&solution, ""),
        ["check", "bet50", "bet100", "allin"]
    );
}

#[test]
fn a_path_reaches_the_same_node_as_its_actions() {
    let solution = solved(1000.0, BetTree::default());
    let by_path = solution.node_at("check/bet50/raise3").unwrap();
    let by_actions = solution.node(&[Action::Check, Action::Bet(0.5), Action::Raise(3.0)]);
    assert_eq!(Some(by_path), by_actions);
    assert_eq!(Ok(solution.root()), solution.node_at(""));
}

#[test]
fn an_unknown_step_reports_where_and_what_was_possible() {
    let solution = solved(1000.0, BetTree::default());
    let error = solution.node_at("check/bet75").unwrap_err();
    assert_eq!(
        error,
        PathError::UnknownAction {
            step: 2,
            found: "bet75".to_string(),
            available: vec![
                Action::Check,
                Action::Bet(0.5),
                Action::Bet(1.0),
                Action::AllIn
            ],
        }
    );
    assert_eq!(
        error.to_string(),
        "액션 경로의 2번째 단계 'bet75'은(는) 없는 행동입니다. 가능한 액션: check, bet50, bet100, allin"
    );
    // 빈 단계도 틀린 단계다.
    for (path, step) in [("check/", 2), ("/check", 1), ("check//check", 2)] {
        let error = solution.node_at(path).unwrap_err();
        assert!(
            matches!(&error, PathError::UnknownAction { step: at, found, .. } if *at == step && found.is_empty()),
            "{path}: {error:?}"
        );
    }
}

#[test]
fn a_path_into_a_finished_hand_is_an_error() {
    let solution = solved(1000.0, BetTree::default());

    let at_the_end = solution.node_at("bet50/call").unwrap_err();
    assert_eq!(at_the_end, PathError::HandOver { step: 2 });
    assert!(at_the_end.to_string().contains("2번째"));

    let past_the_end = solution.node_at("bet50/fold/check").unwrap_err();
    assert_eq!(
        past_the_end,
        PathError::UnknownAction {
            step: 3,
            found: "check".to_string(),
            available: Vec::new(),
        }
    );
    assert!(past_the_end.to_string().contains("핸드가 끝나"));
}

#[test]
fn a_river_spot_with_several_sizes_and_raises_converges() {
    let spot = SpotConfig {
        oop_range: "AA,KK,TT,AKs,KQs,JTs,98s,A5s".parse().unwrap(),
        ip_range: "QQ,JJ,77,AQs,KJs,QJs,87s,A4s".parse().unwrap(),
        target_exploitability: 0.005,
        max_iterations: 5_000,
        ..spot(
            400.0,
            BetTree {
                raise_cap: 2,
                ..BetTree::default()
            },
        )
    };
    let solution = solve(&spot).unwrap();
    assert!(solution.iterations() < 5_000);
    assert!(solution.exploitability() <= 0.005);
}
