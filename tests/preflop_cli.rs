//! `--preflop`의 JSON 출력.

use std::process::{Command, Output};

use gto_solver::{HandClass, PreflopActions, PreflopGame, PreflopSolveConfig};
use serde_json::{Value, json};

fn preflop(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gto-solver"))
        .arg("--preflop")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn preflop_option_prints_every_decision() {
    let output = preflop(&["10"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("exploitability"), "{stderr}");
    assert!(stderr.contains("승률로 어림"), "{stderr}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    let game = PreflopGame::new(10.0, &PreflopActions::default()).unwrap();
    let flop_values = game.equity_flop_values(0.85).unwrap();
    let solution = game
        .solve(&flop_values, &PreflopSolveConfig::default())
        .unwrap();
    let values = &solution.values;
    assert_eq!(json["starting_stack"], 10.0);
    assert_eq!(json["flop_values"]["method"], "equity_approximation");
    assert_eq!(json["flop_values"]["oop_factor"], 0.85);
    let note = json["flop_values"]["note"].as_str().unwrap();
    assert!(note.contains("승률로 어림"), "{note}");
    assert_eq!(json["exploitability"], values.exploitability);
    assert_eq!(json["iterations"], solution.iterations);
    assert!(json["total_seconds"].as_f64().unwrap() > 0.0);
    assert_eq!(json["sb_average_ev"], values.sb_average_ev);
    assert_eq!(json["bb_average_ev"], values.bb_average_ev);

    let decisions = json["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 10);
    assert_eq!(decisions[0]["path"], "");
    assert_eq!(decisions[0]["player"], "sb");
    assert_eq!(
        decisions[0]["actions"],
        json!(["fold", "limp", "raise2bb", "allin"])
    );
    for (d, decision) in decisions.iter().enumerate() {
        let expected = &values.decisions[d];
        assert_eq!(decision["path"], game.decisions()[d].path);
        assert_eq!(decision["reach"], expected.reach);
        assert_eq!(
            decision["average_frequencies"],
            json!(expected.average_frequencies)
        );
        let rows = decision["hand_classes"].as_array().unwrap();
        assert_eq!(rows.len(), HandClass::COUNT);
        for (row, hand_class) in rows.iter().zip(HandClass::all()) {
            let i = hand_class.index();
            let frequencies: Vec<f64> = solution.strategy.frequencies[d]
                .iter()
                .map(|action| action[i])
                .collect();
            let evs: Vec<_> = expected.action_evs.iter().map(|evs| evs[i]).collect();
            assert_eq!(row["hand_class"], hand_class.to_string());
            assert_eq!(row["reach"], expected.class_reach[i]);
            assert_eq!(row["frequencies"], json!(frequencies));
            assert_eq!(row["action_evs"], json!(evs));
        }
    }
    let flops = json["flops"].as_array().unwrap();
    assert_eq!(flops.len(), 4);
    for (flop, (expected, values)) in flops.iter().zip(game.flops().iter().zip(&values.flops)) {
        assert_eq!(
            *flop,
            json!({
                "path": expected.path,
                "pot": expected.pot,
                "effective_stack": expected.effective_stack,
                "reach": values.reach,
            })
        );
    }
}

#[test]
fn bad_preflop_arguments_fail_with_a_reason() {
    for (stack, expected) in [("0.9", "1bb 이상"), ("nan", "1bb 이상"), ("열", "숫자")] {
        let output = preflop(&[stack]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stack}: {stderr}");
        assert!(stderr.contains(expected), "{stack}: {stderr}");
        assert!(output.stdout.is_empty(), "{stack}");
    }
    let output = preflop(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--preflop"));
}

#[test]
fn the_iteration_can_be_sized_without_solving() {
    let output = preflop(&["10", "--estimate"]);
    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["starting_stack"], 10.0);
    assert_eq!(json["max_rounds"], 5);
    let flops = json["flops"].as_array().unwrap();
    assert_eq!(flops.len(), 4);
    assert_eq!(flops[0]["path"], "limp/check");
    assert_eq!(flops[0]["target_exploitability"], 0.005);
    let number = |value: &Value| value.as_f64().unwrap();
    assert!(number(&flops[0]["round_gib"]) < number(&flops[0]["check_gib"]));
    assert_eq!(json["rough_rounds"], 4);
    assert!(number(&json["rough_round_seconds"]) < number(&json["round_seconds"]));
    let longest = |json: &Value| {
        let rounds = |count: &str, seconds: &str| number(&json[count]) * number(&json[seconds]);
        rounds("rough_rounds", "rough_round_seconds")
            + rounds("max_rounds", "round_seconds")
            + number(&json["check_seconds"])
    };
    let expected = longest(&json);
    assert!((number(&json["max_seconds"]) - expected).abs() < 1e-6 * expected);

    let output = preflop(&["10", "--estimate", "--flop-target", "0.0015"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["flops"][0]["target_exploitability"], 0.0015);

    let output = preflop(&["10", "--estimate", "--max-rounds", "10"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["max_rounds"], 10);
    let expected = longest(&json);
    assert!((number(&json["max_seconds"]) - expected).abs() < 1e-6 * expected);

    // 그래픽카드로 풀어도 크기는 같고 시간만 준다.
    let output = preflop(&["10", "--estimate", "--gpu"]);
    let on_gpu: Value = serde_json::from_slice(&output.stdout).unwrap();
    let output = preflop(&["10", "--estimate"]);
    let on_cpu: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(on_gpu["flops"], on_cpu["flops"]);
    assert!(number(&on_gpu["max_seconds"]) < number(&on_cpu["max_seconds"]));
}

#[cfg(not(all(any(windows, target_os = "macos"), feature = "gpu")))]
#[test]
fn solving_on_the_gpu_needs_the_feature() {
    let folder = std::env::temp_dir().join(format!("riverline-no-gpu-{}", std::process::id()));
    let output = preflop(&["10", "--solve-flops", folder.to_str().unwrap(), "--gpu"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--features gpu"));
    assert!(!folder.exists());
}

#[test]
fn wrong_iteration_options_are_refused() {
    for (args, code) in [
        (&["10", "--solve-flops"][..], 2),
        (&["10", "--unknown"], 2),
        // 플랍을 풀지 않으면 목표가 뜻이 없다.
        (&["10", "--flop-target", "0.005"], 2),
        (&["10", "--gpu"], 2),
        (&["10", "--max-rounds", "10"], 2),
        (&["10", "--estimate", "--max-rounds"], 2),
        (&["10", "--estimate", "--max-rounds", "0"], 1),
        (&["10", "--estimate", "--max-rounds", "abc"], 1),
        // 0.5%를 0.5로 적은 실수.
        (&["10", "--estimate", "--flop-target", "0.5"], 1),
        (&["10", "--estimate", "--flop-target", "0"], 1),
        (&["10", "--estimate", "--flop-target", "abc"], 1),
    ] {
        let output = preflop(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}
