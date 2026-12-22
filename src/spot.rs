//! 스팟 설정.

use std::fmt;

use crate::card::{Card, CardSet};
use crate::combo::Combo;

/// 헤즈업의 두 플레이어.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Player {
    /// 먼저 행동하는 플레이어(Out of Position).
    Oop,
    /// 나중에 행동하는 플레이어(In Position).
    Ip,
}

impl fmt::Display for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Player::Oop => "OOP",
            Player::Ip => "IP",
        })
    }
}

/// 풀 스팟의 설정.
#[derive(Clone, PartialEq, Debug)]
pub struct SpotConfig {
    /// 리버까지 고정된 보드 5장.
    pub board: Vec<Card>,
    /// OOP의 레인지. 보드와 겹치는 콤보는 풀 때 빠진다.
    pub oop_range: Vec<Combo>,
    /// IP의 레인지. 보드와 겹치는 콤보는 풀 때 빠진다.
    pub ip_range: Vec<Combo>,
    /// 시작 팟(칩).
    pub starting_pot: f64,
    /// 유효 스택(칩).
    pub effective_stack: f64,
    /// 벳 크기. 팟 대비 비율이며 1.0이 팟 크기다. 유효 스택을 넘으면 올인이 된다.
    pub bet_size: f64,
    /// 이 값 이하가 되면 멈춘다. 시작 팟 대비 비율이다.
    pub target_exploitability: f64,
    pub max_iterations: u32,
}

/// 풀이 설정만 채운 기본값이다. 보드, 레인지, 칩, 벳 크기는 비어 있어 직접 넣어야 한다.
impl Default for SpotConfig {
    fn default() -> SpotConfig {
        SpotConfig {
            board: Vec::new(),
            oop_range: Vec::new(),
            ip_range: Vec::new(),
            starting_pot: 0.0,
            effective_stack: 0.0,
            bet_size: 0.0,
            target_exploitability: 0.005,
            max_iterations: 10_000,
        }
    }
}

/// 스팟 설정이 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Debug)]
pub enum SpotError {
    /// 보드가 5장이 아니다.
    BoardSize(usize),
    DuplicateBoardCard(Card),
    DuplicateCombo {
        player: Player,
        combo: Combo,
    },
    /// 보드와 겹치는 콤보를 빼고 나면 레인지에 남는 콤보가 없다.
    EmptyRange(Player),
    /// 모든 콤보 쌍이 카드를 공유해서 두 레인지가 함께 나올 수 없다.
    NoPossibleDeal,
    InvalidStartingPot(f64),
    InvalidEffectiveStack(f64),
    InvalidBetSize(f64),
    InvalidTargetExploitability(f64),
    ZeroMaxIterations,
}

impl fmt::Display for SpotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpotError::BoardSize(size) => {
                write!(f, "보드는 5장이어야 하는데 {size}장입니다")
            }
            SpotError::DuplicateBoardCard(card) => {
                write!(f, "보드에 {card}가 두 번 이상 있습니다")
            }
            SpotError::DuplicateCombo { player, combo } => {
                write!(f, "{player} 레인지에 콤보 {combo}가 두 번 이상 있습니다")
            }
            SpotError::EmptyRange(player) => {
                write!(f, "{player} 레인지에 보드와 겹치지 않는 콤보가 없습니다")
            }
            SpotError::NoPossibleDeal => {
                f.write_str("두 레인지의 모든 콤보가 서로 겹쳐서 카드를 나눠 줄 수 없습니다")
            }
            SpotError::InvalidStartingPot(value) => {
                write!(f, "시작 팟은 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidEffectiveStack(value) => {
                write!(f, "유효 스택은 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidBetSize(value) => {
                write!(f, "벳 크기는 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidTargetExploitability(value) => {
                write!(f, "목표 exploitability는 0 이상이어야 합니다: {value}")
            }
            SpotError::ZeroMaxIterations => f.write_str("최대 반복 횟수는 1 이상이어야 합니다"),
        }
    }
}

impl std::error::Error for SpotError {}

/// 검증을 마치고 풀이에 바로 쓸 수 있게 정리한 스팟.
pub(crate) struct Spot {
    pub(crate) board: CardSet,
    /// 보드와 겹치는 콤보를 뺀 레인지.
    oop_range: Vec<Combo>,
    ip_range: Vec<Combo>,
    /// 유효 스택을 넘지 않는 벳. 시작 팟 대비 비율이다.
    pub(crate) bet: f64,
    pub(crate) target_exploitability: f64,
    pub(crate) max_iterations: u32,
}

impl Spot {
    pub(crate) fn new(config: &SpotConfig) -> Result<Spot, SpotError> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !positive(config.starting_pot) {
            return Err(SpotError::InvalidStartingPot(config.starting_pot));
        }
        if !positive(config.effective_stack) {
            return Err(SpotError::InvalidEffectiveStack(config.effective_stack));
        }
        if !positive(config.bet_size) {
            return Err(SpotError::InvalidBetSize(config.bet_size));
        }
        let target_exploitability = config.target_exploitability;
        if !(target_exploitability.is_finite() && target_exploitability >= 0.0) {
            return Err(SpotError::InvalidTargetExploitability(
                target_exploitability,
            ));
        }
        if config.max_iterations == 0 {
            return Err(SpotError::ZeroMaxIterations);
        }

        let board = river_board(&config.board)?;
        let oop_range = playable_range(Player::Oop, &config.oop_range, board)?;
        let ip_range = playable_range(Player::Ip, &config.ip_range, board)?;
        let can_be_dealt = oop_range.iter().any(|oop| {
            let oop_cards = oop.cards().into_iter().collect();
            ip_range.iter().any(|ip| !ip.overlaps(oop_cards))
        });
        if !can_be_dealt {
            return Err(SpotError::NoPossibleDeal);
        }

        Ok(Spot {
            board,
            oop_range,
            ip_range,
            bet: config
                .bet_size
                .min(config.effective_stack / config.starting_pot),
            target_exploitability,
            max_iterations: config.max_iterations,
        })
    }

    pub(crate) fn range(&self, player: Player) -> &[Combo] {
        match player {
            Player::Oop => &self.oop_range,
            Player::Ip => &self.ip_range,
        }
    }
}

fn river_board(cards: &[Card]) -> Result<CardSet, SpotError> {
    if cards.len() != 5 {
        return Err(SpotError::BoardSize(cards.len()));
    }
    let mut board = CardSet::default();
    for &card in cards {
        if board.contains(card) {
            return Err(SpotError::DuplicateBoardCard(card));
        }
        board.insert(card);
    }
    Ok(board)
}

/// 중복 콤보가 없는지 확인하고, 보드와 겹치는 콤보를 뺀다.
fn playable_range(
    player: Player,
    range: &[Combo],
    board: CardSet,
) -> Result<Vec<Combo>, SpotError> {
    let mut seen = [false; Combo::COUNT];
    for &combo in range {
        if std::mem::replace(&mut seen[combo.index()], true) {
            return Err(SpotError::DuplicateCombo { player, combo });
        }
    }
    let playable: Vec<Combo> = range
        .iter()
        .copied()
        .filter(|combo| !combo.overlaps(board))
        .collect();
    if playable.is_empty() {
        return Err(SpotError::EmptyRange(player));
    }
    Ok(playable)
}
