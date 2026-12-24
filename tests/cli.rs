//! CLI 종단 테스트.

use std::path::PathBuf;
use std::process::{Command, Output};

use gto_solver::{
    BetSize, BetTree, HandClass, PushFoldConfig, SpotConfig, parse_cards, solve, solve_push_fold,
};
use serde_json::{Value, json};

/// 설정 파일을 임시 폴더에 쓰고 CLI를 실행한다. `name`은 테스트끼리 겹치지 않아야 한다.
fn run(name: &str, config: &str) -> Output {
    run_with(&[], name, config)
}

/// [`run`]과 같고 설정 파일 앞에 `options`를 넘긴다.
fn run_with(options: &[&str], name: &str, config: &str) -> Output {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.json"));
    std::fs::write(&path, config).unwrap();
    Command::new(env!("CARGO_BIN_EXE_gto-solver"))
        .args(options)
        .arg(&path)
        .output()
        .unwrap()
}

fn spot_json() -> Value {
    json!({
        "board": "QhQd8s5c2h",
        "oop_range": "88,76s,AA:0.5",
        "ip_range": "AA,KK",
        "starting_pot": 100,
        "effective_stack": 300,
        "bet_tree": { "river": [0.5, "allin"], "raise_cap": 0 },
        "target_exploitability": 0.002,
        "max_iterations": 500
    })
}

#[test]
fn output_matches_the_library_result() {
    let output = run("matches_library", &spot_json().to_string());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    let expected = solve(&SpotConfig {
        board: parse_cards("QhQd8s5c2h").unwrap(),
        oop_range: "88,76s,AA:0.5".parse().unwrap(),
        ip_range: "AA,KK".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 300.0,
        previous_aggressor: None,
        bet_tree: BetTree {
            river: vec![BetSize::Pot(0.5), BetSize::AllIn],
            raise_cap: 0,
            ..BetTree::default()
        },
        target_exploitability: 0.002,
        max_iterations: 500,
        threads: 0,
    })
    .unwrap();
    let root = expected.root();

    assert_eq!(
        json["exploitability"].as_f64(),
        Some(expected.exploitability())
    );
    assert_eq!(json["iterations"], expected.iterations());
    assert_eq!(json["root"]["player"], root.player.to_string());
    let actions: Vec<String> = root.actions.iter().map(ToString::to_string).collect();
    assert_eq!(json["root"]["actions"], json!(actions));

    let combos = json["root"]["combos"].as_array().unwrap();
    assert_eq!(combos.len(), root.combos.len());
    for (actual, expected) in combos.iter().zip(&root.combos) {
        assert_eq!(actual["combo"], expected.combo.to_string());
        assert_eq!(
            actual["weight"].as_f64().map(|w| w as f32),
            Some(expected.weight)
        );
        let frequencies: Vec<f32> = actual["frequencies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_f64().unwrap() as f32)
            .collect();
        assert_eq!(frequencies, expected.frequencies);
    }
}

#[test]
fn config_with_a_utf8_bom_is_accepted() {
    // Windows의 일부 편집기와 PowerShell은 UTF-8 파일 앞에 BOM을 붙인다.
    let output = run("bom", &format!("\u{feff}{}", spot_json()));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn bad_config_fails_with_a_readable_message() {
    let with = |key: &str, value: Value| {
        let mut config = spot_json();
        config[key] = value;
        config.to_string()
    };
    // (이름, 설정 파일 내용, 오류 메시지에 있어야 하는 말)
    let cases = [
        ("broken_json", "{ \"board\": ".to_string(), "JSON"),
        ("unknown_key", with("startingpot", json!(1)), "startingpot"),
        ("bad_card", with("board", json!("QhQd8s5cXx")), "board"),
        ("short_board", with("board", json!("QhQd")), "5장"),
        ("bad_range", with("ip_range", json!("AA,ZZ")), "ip_range"),
        ("bad_pot", with("starting_pot", json!(0)), "시작 팟"),
        (
            "bad_bet_size",
            with("bet_tree", json!({ "river": ["pot"] })),
            "allin",
        ),
    ];

    for (name, config, expected) in cases {
        let output = run(name, &config);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.contains(expected), "{name}: {stderr}");
        assert!(!stderr.contains("panicked"), "{name}: {stderr}");
        assert!(output.stdout.is_empty(), "{name}");
    }
}

#[test]
fn missing_file_fails_with_its_path() {
    let output = Command::new(env!("CARGO_BIN_EXE_gto-solver"))
        .arg("no-such-config.json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no-such-config.json"));
}

#[test]
fn progress_goes_to_stderr() {
    let output = run("progress", &spot_json().to_string());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let last = stderr.lines().last().unwrap();
    assert!(
        last.starts_with(&format!("반복 {}:", json["iterations"])),
        "{stderr}"
    );
    assert!(last.contains("exploitability"), "{stderr}");
}

#[test]
fn turn_board_and_donk_settings_are_read() {
    let mut config = spot_json();
    config["board"] = json!("QhQd8s5c");
    config["bet_tree"] = json!({ "turn": [0.5], "river": [1.0], "raise_cap": 0 });
    config["max_iterations"] = json!(20);
    config["previous_aggressor"] = json!("ip");

    let actions = |name: &str, config: &Value| {
        let output = run(name, &config.to_string());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        json["root"]["actions"].clone()
    };
    assert_eq!(actions("turn_no_donk", &config), json!(["check"]));
    config["bet_tree"]["donk_bet"] = json!(true);
    assert_eq!(actions("turn_donk", &config), json!(["check", "bet50"]));
}

/// 턴과 리버를 체크만 하는 플랍 스팟. 트리가 수백 MB라 최대 메모리가 트리 크기를 드러낸다.
fn flop_json() -> Value {
    json!({
        "board": "Ks7d2c",
        "oop_range": "AA,76s",
        "ip_range": "KK,AQs",
        "starting_pot": 100,
        "effective_stack": 500,
        "bet_tree": { "flop": [0.75], "turn": [], "river": [], "raise_cap": 0 },
        "max_iterations": 2
    })
}

#[test]
fn output_reports_performance_and_the_estimate_comes_first() {
    let output = run("performance", &flop_json().to_string());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(json["iterations"], 2);
    let total = json["total_seconds"].as_f64().unwrap();
    let per_iteration = json["seconds_per_iteration"].as_f64().unwrap();
    assert!(per_iteration > 0.0 && per_iteration * 2.0 < total);

    let first = stderr.lines().next().unwrap();
    assert!(
        first.contains("노드") && first.contains("예상 메모리"),
        "{stderr}"
    );
    assert!(!stderr.contains("경고"), "{stderr}");

    // 이 프로세스는 풀이 하나만 하므로 최대 메모리는 예상치 근처여야 한다.
    let estimate = json["estimated_memory_bytes"].as_u64().unwrap();
    let peak = json["peak_memory_bytes"].as_u64().unwrap();
    assert!(
        peak > estimate * 7 / 10 && peak < estimate * 12 / 10 + 50_000_000,
        "예상 {estimate}, 실제 {peak}"
    );
}

#[test]
fn estimate_option_reports_the_tree_size_without_solving() {
    // 레이즈를 두 번까지 늘린 100bb 싱글 레이즈드 팟 플랍은 풀기에는 너무 크다.
    let config = json!({
        "board": "Ks7d2c",
        "oop_range": "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,ATo+,KJo+,QJo",
        "ip_range": "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,ATo+,KJo+,QJo",
        "starting_pot": 5.5,
        "effective_stack": 97.5,
        "bet_tree": { "raise_cap": 2 }
    });
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("estimate_only.json");
    std::fs::write(&path, config.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gto-solver"))
        .arg("--estimate")
        .arg(&path)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(json["nodes"].as_u64() > json["decision_nodes"].as_u64());
    assert!(json["estimated_memory_bytes"].as_u64().unwrap() > 6 << 30);
    assert!(
        stderr.contains("경고") && stderr.contains("6GB"),
        "{stderr}"
    );
}

#[test]
fn node_option_prints_only_that_node() {
    let output = run_with(
        &["--node", "check"],
        "node_option",
        &spot_json().to_string(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    let mut keys: Vec<&String> = json.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["actions", "average_frequencies", "combos", "player"]);
    assert_eq!(json["player"], "IP");
    assert_eq!(
        json["average_frequencies"].as_array().unwrap().len(),
        json["actions"].as_array().unwrap().len()
    );
    let combo = &json["combos"][0];
    for key in ["frequencies", "ev", "equity"] {
        assert!(!combo[key].is_null(), "{key}: {combo}");
    }
}

#[test]
fn unknown_node_path_fails_with_the_available_actions() {
    let output = run_with(&["--node", "bet33"], "bad_node", &spot_json().to_string());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("check, bet50, allin"), "{stderr}");
    assert!(output.stdout.is_empty());
}

/// 풀기 전에 끝났어야 하는 실행. 진행 상황("반복")이 한 줄도 없고 `expected`를 모두 안내한다.
fn assert_rejected_before_solving(output: &Output, name: &str, expected: &[&str]) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{name}: {stderr}");
    for word in expected {
        assert!(stderr.contains(word), "{name}: {stderr}");
    }
    assert!(!stderr.contains("반복 "), "{name}: {stderr}");
    assert!(output.stdout.is_empty(), "{name}");
}

#[test]
fn bad_node_path_fails_before_solving() {
    let mut config = spot_json();
    config["board"] = json!("Ks7d2c5h");
    config["previous_aggressor"] = json!("ip");
    config["bet_tree"] = json!({});
    // (액션 경로, 오류 메시지에 있어야 하는 말)
    let cases = [
        ("check/bet33", "check, bet50, bet100"),
        ("check/check/Kh", "river:<카드>"),
        ("check/check/river:Ks", "river:<카드>"),
        ("check/check", "river 카드가 깔리는 지점"),
        ("check/bet50/fold", "핸드가 끝나"),
        ("check/bet100/allin/call/river:2h", "핸드가 끝나"),
    ];
    for (path, expected) in cases {
        let output = run_with(&["--node", path], "bad_node_early", &config.to_string());
        assert_rejected_before_solving(&output, path, &[expected]);
    }
}

#[test]
fn node_option_follows_a_path_through_a_dealt_card() {
    let mut config = spot_json();
    config["board"] = json!("QhQd8s5c");
    config["bet_tree"] = json!({ "turn": [0.5], "river": [1.0], "raise_cap": 0 });
    config["max_iterations"] = json!(10);
    let output = run_with(
        &["--node", "check/check/river:2h"],
        "node_after_card",
        &config.to_string(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn target_exploitability_written_as_a_percentage_is_rejected() {
    for (name, target) in [("target_percent", 0.5), ("target_limit", 0.05)] {
        let mut config = spot_json();
        config["target_exploitability"] = json!(target);
        let output = run(name, &config.to_string());
        assert_rejected_before_solving(&output, name, &["target_exploitability", "0.005"]);
    }
}

#[test]
fn bet_size_written_as_a_percentage_is_rejected() {
    for street in ["flop", "turn", "river"] {
        let mut config = spot_json();
        config["bet_tree"] = json!({ street: [0.5, 50] });
        let name = format!("bet_percent_{street}");
        let output = run(&name, &config.to_string());
        assert_rejected_before_solving(&output, &name, &[street, "50", "0.33"]);
    }
    // 팟의 10배까지는 오버벳으로 받는다.
    let mut config = spot_json();
    config["bet_tree"] = json!({ "river": [10], "raise_cap": 0 });
    config["max_iterations"] = json!(10);
    assert!(run("bet_limit", &config.to_string()).status.success());
}

fn push_fold(stack: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gto-solver"))
        .args(["--push-fold", stack])
        .output()
        .unwrap()
}

#[test]
fn push_fold_option_prints_every_hand_class() {
    let output = push_fold("10");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("exploitability"), "{stderr}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    let expected = solve_push_fold(&PushFoldConfig {
        starting_stack: 10.0,
        ..PushFoldConfig::default()
    })
    .unwrap();
    let (strategy, values) = (&expected.strategy, &expected.values);
    assert_eq!(json["starting_stack"], 10.0);
    assert_eq!(json["exploitability"], values.exploitability);
    assert_eq!(json["iterations"], expected.iterations);
    assert!(json["total_seconds"].as_f64().unwrap() > 0.0);
    assert_eq!(json["sb"]["average_ev"], values.sb_average_ev);
    assert_eq!(json["bb"]["average_ev"], values.bb_average_ev);
    assert_eq!(json["sb"]["actions"], json!(["fold", "allin"]));
    assert_eq!(json["bb"]["actions"], json!(["fold", "call"]));
    assert_eq!(
        json["sb"]["average_frequencies"][1],
        json!(values.average_all_in)
    );
    assert_eq!(
        json["bb"]["average_frequencies"][1],
        json!(values.average_call)
    );
    for player in ["sb", "bb"] {
        let rows = json[player]["hand_classes"].as_array().unwrap();
        assert_eq!(rows.len(), HandClass::COUNT);
        for (i, (row, hand_class)) in rows.iter().zip(HandClass::all()).enumerate() {
            let (frequency, evs) = if player == "sb" {
                (strategy.all_in[i], json!([-0.5, values.all_in_ev[i]]))
            } else {
                (strategy.call[i], json!([-1.0, values.call_ev[i]]))
            };
            assert_eq!(row["hand_class"], hand_class.to_string());
            assert_eq!(row["frequencies"], json!([1.0 - frequency, frequency]));
            assert_eq!(row["action_evs"], evs);
        }
    }
}

#[test]
fn bad_push_fold_stack_fails_with_a_reason() {
    // (시작 스택, 오류 메시지에 있어야 하는 말)
    let cases = [
        ("0.9", "1bb 이상"),
        ("-5", "1bb 이상"),
        ("nan", "1bb 이상"),
        ("inf", "1bb 이상"),
        ("열", "숫자"),
        ("", "숫자"),
    ];
    for (stack, expected) in cases {
        let output = push_fold(stack);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stack}: {stderr}");
        assert!(stderr.contains(expected), "{stack}: {stderr}");
        assert!(output.stdout.is_empty(), "{stack}");
    }
    assert!(push_fold("1").status.success());
}
