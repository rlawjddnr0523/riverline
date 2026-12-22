//! 잘못된 스팟 설정이 알맞은 오류를 내는지 확인한다.

use gto_solver::{Card, Combo, Player, SpotConfig, SpotError, solve};

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

fn combo(text: &str) -> Combo {
    Combo::new(card(&text[..2]), card(&text[2..])).unwrap()
}

fn valid_spot() -> SpotConfig {
    SpotConfig {
        board: ["Qh", "Qd", "8s", "5c", "2h"].map(card).to_vec(),
        oop_range: vec![combo("8h8d"), combo("7c6c")],
        ip_range: vec![combo("AcAd")],
        starting_pot: 100.0,
        effective_stack: 100.0,
        bet_size: 1.0,
        ..SpotConfig::default()
    }
}

/// 올바른 설정을 `change`로 망가뜨려 풀었을 때의 오류.
fn error(change: impl FnOnce(&mut SpotConfig)) -> SpotError {
    let mut spot = valid_spot();
    assert!(solve(&spot).is_ok());
    change(&mut spot);
    solve(&spot).err().expect("오류가 나야 한다")
}

#[test]
fn board_must_have_exactly_five_cards() {
    assert_eq!(
        error(|spot| spot.board.truncate(4)),
        SpotError::BoardSize(4)
    );
    assert_eq!(
        error(|spot| spot.board.push(card("3c"))),
        SpotError::BoardSize(6)
    );
}

#[test]
fn board_cards_must_be_distinct() {
    assert_eq!(
        error(|spot| spot.board[4] = card("Qh")),
        SpotError::DuplicateBoardCard(card("Qh"))
    );
}

#[test]
fn a_combo_can_appear_only_once_in_a_range() {
    assert_eq!(
        error(|spot| spot.ip_range.push(combo("AdAc"))),
        SpotError::DuplicateCombo {
            player: Player::Ip,
            combo: combo("AcAd"),
        }
    );
}

#[test]
fn ranges_must_have_a_combo_left_after_removing_board_cards() {
    assert_eq!(
        error(|spot| spot.oop_range.clear()),
        SpotError::EmptyRange(Player::Oop)
    );
    assert_eq!(
        error(|spot| spot.ip_range = vec![combo("QhAs")]),
        SpotError::EmptyRange(Player::Ip)
    );
}

#[test]
fn ranges_must_allow_at_least_one_deal() {
    // 두 플레이어가 모두 Ac를 들 수는 없다.
    assert_eq!(
        error(|spot| spot.oop_range = vec![combo("AcKc")]),
        SpotError::NoPossibleDeal
    );
}

#[test]
fn chips_and_bet_size_must_be_positive_and_finite() {
    for value in [0.0, -1.0, f64::INFINITY] {
        assert_eq!(
            error(|spot| spot.starting_pot = value),
            SpotError::InvalidStartingPot(value)
        );
        assert_eq!(
            error(|spot| spot.effective_stack = value),
            SpotError::InvalidEffectiveStack(value)
        );
        assert_eq!(
            error(|spot| spot.bet_size = value),
            SpotError::InvalidBetSize(value)
        );
    }
    assert!(matches!(
        error(|spot| spot.bet_size = f64::NAN),
        SpotError::InvalidBetSize(_)
    ));
}

#[test]
fn stopping_rule_must_be_usable() {
    assert_eq!(
        error(|spot| spot.target_exploitability = -0.1),
        SpotError::InvalidTargetExploitability(-0.1)
    );
    assert!(matches!(
        error(|spot| spot.target_exploitability = f64::NAN),
        SpotError::InvalidTargetExploitability(_)
    ));
    assert_eq!(
        error(|spot| spot.max_iterations = 0),
        SpotError::ZeroMaxIterations
    );
}

#[test]
fn errors_name_the_offending_cards_in_their_message() {
    let duplicate_card = error(|spot| spot.board[4] = card("Qh"));
    assert!(duplicate_card.to_string().contains("Qh"));

    let duplicate_combo = error(|spot| spot.ip_range.push(combo("AdAc")));
    assert!(duplicate_combo.to_string().contains("AdAc"));
}
