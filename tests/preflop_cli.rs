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
