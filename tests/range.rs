//! 경계 1(스팟 풀이 공개 인터페이스)로 확인하는 레인지 문법.

use gto_solver::{Action, Card, Range, SpotConfig, solve};

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

/// 보드 `board`에서 OOP가 `range`를 들 때 루트 노드의 (콤보, 가중치). 콤보 표기순.
fn root_combos_on(board: &str, range: &str) -> Vec<(String, f32)> {
    let spot = SpotConfig {
        board: board.split_whitespace().map(card).collect(),
        oop_range: range.parse().unwrap(),
        // 보드와 OOP 레인지에 거의 걸리지 않는 상대 콤보.
        ip_range: "3c2d".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 100.0,
        bet_size: 1.0,
        max_iterations: 1,
        ..SpotConfig::default()
    };
    let mut combos: Vec<_> = solve(&spot)
        .unwrap()
        .root()
        .combos
        .iter()
        .map(|c| (c.combo.to_string(), c.weight))
        .collect();
    combos.sort_by(|a, b| a.0.cmp(&b.0));
    combos
}

/// 레인지 문자열에 적힌 콤보와 겹치지 않는 보드에서의 루트 콤보.
fn root_combos(range: &str) -> Vec<(String, f32)> {
    root_combos_on("7h 6h 5h 4s 3s", range)
}

/// 공백으로 구분한 콤보를 모두 가중치 `weight`로.
fn weighted(combos: &str, weight: f32) -> Vec<(String, f32)> {
    let mut combos: Vec<_> = combos
        .split_whitespace()
        .map(|c| (c.to_string(), weight))
        .collect();
    combos.sort_by(|a, b| a.0.cmp(&b.0));
    combos
}

const AA: &str = "AdAc AhAc AsAc AhAd AsAd AsAh";
const AKS: &str = "AcKc AdKd AhKh AsKs";
const AKO: &str = "AcKd AcKh AcKs AdKc AdKh AdKs AhKc AhKd AhKs AsKc AsKd AsKh";

#[test]
fn pocket_pair_class_has_six_combos() {
    assert_eq!(root_combos("AA"), weighted(AA, 1.0));
}

#[test]
fn suited_offsuit_and_both() {
    assert_eq!(root_combos("AKs"), weighted(AKS, 1.0));
    assert_eq!(root_combos("AKo"), weighted(AKO, 1.0));
    assert_eq!(root_combos("AK"), weighted(&format!("{AKS} {AKO}"), 1.0));
    assert_eq!(root_combos("KA"), root_combos("AK"));
}

/// `expanded`는 `range`를 핸드 클래스로 풀어 쓴 것이다.
fn assert_same(range: &str, expanded: &str) {
    assert_eq!(root_combos(range), root_combos(expanded), "{range}");
}

#[test]
fn dash_ranges_cover_both_ends() {
    assert_same("QQ-99", "QQ,JJ,TT,99");
    assert_same("99-QQ", "QQ-99");
    assert_same("A5s-A2s", "A5s,A4s,A3s,A2s");
    assert_same("KTo-K8o", "KTo,K9o,K8o");
    assert_same("A9-A8", "A9s,A9o,A8s,A8o");
}

#[test]
fn plus_raises_the_pair_or_the_kicker() {
    assert_same("QQ+", "QQ,KK,AA");
    assert_same("ATs+", "ATs,AJs,AQs,AKs");
    assert_same("KJo+", "KJo,KQo");
    assert_same("QT+", "QTs,QTo,QJs,QJo");
    assert_same("AKs+", "AKs");
}

#[test]
fn individual_combos_in_either_card_order() {
    assert_eq!(root_combos("AsKh,2c2d"), weighted("AsKh 2d2c", 1.0));
    assert_eq!(root_combos("KhAs"), weighted("AsKh", 1.0));
}

#[test]
fn weights_apply_to_every_combo_of_an_item() {
    let mut expected = weighted(AKS, 0.25);
    expected.extend(weighted(AA, 1.0));
    expected.extend(weighted("KdQd", 0.5));
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(root_combos(" AA , AKs:0.25,KdQd:0.5\n"), expected);
}

#[test]
fn zero_weight_leaves_the_combo_out() {
    assert_eq!(root_combos("AA:0,AKs"), weighted(AKS, 1.0));
}

#[test]
fn combos_overlapping_the_board_are_dropped() {
    assert_eq!(
        root_combos_on("As Kd 7h 4c 2s", "AA:0.5,AsQs"),
        weighted("AdAc AhAc AhAd", 0.5)
    );
}

#[test]
fn board_cards_are_dropped_from_the_ip_range_too() {
    let spot = SpotConfig {
        board: "As Kd 7h 4c 2s".split_whitespace().map(card).collect(),
        oop_range: "3c3d".parse().unwrap(),
        ip_range: "AA:0.5".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 100.0,
        bet_size: 1.0,
        max_iterations: 1,
        ..SpotConfig::default()
    };
    let after_check = solve(&spot).unwrap().node(&[Action::Check]).unwrap();
    assert_eq!(after_check.combos.len(), 3);
    assert!(after_check.combos.iter().all(|c| c.weight == 0.5));
}

/// (입력, 오류 위치(1부터 세는 글자 번호), 원인에 들어갈 말)
#[test]
fn errors_report_position_and_cause() {
    let cases = [
        ("", 1, "비어"),
        ("AA,,KK", 4, "비어"),
        ("AA,", 4, "비어"),
        ("AA,XY", 4, "XY"),
        ("AA, AKx", 5, "AKx"),
        ("AAs", 1, "페어"),
        ("AsAs", 1, "같은 카드"),
        ("AA-KQs", 4, "범위"),
        ("A5s-K2s", 5, "범위"),
        ("A5s-A2o", 5, "범위"),
        ("A5s-", 5, "비어"),
        ("A5s-A2x", 5, "A2x"),
        ("AsKh+", 1, "AsKh+"),
        ("AA,KK:1.5", 7, "0과 1"),
        ("KK:-0.1", 4, "0과 1"),
        ("KK:nan", 4, "0과 1"),
        ("KK:", 4, "0과 1"),
        ("AA,AsAh", 4, "두 번"),
        ("KK:0,QQ+", 6, "두 번"),
        ("한글", 1, "한글"),
        ("AA,한:0.5", 4, "한"),
    ];
    for (text, position, cause) in cases {
        let error = text.parse::<Range>().expect_err(text);
        assert_eq!(error.position(), position, "{text:?}");
        let message = error.to_string();
        assert!(message.contains(cause), "{text:?}: {message}");
        assert!(message.contains(&format!("{position}번째")), "{message}");
    }
}
