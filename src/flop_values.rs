//! 대표 플랍을 풀어 프리플랍의 가치표를 만드는 데 쓰는 스팟과 모으기([ADR 0004]).
//!
//! 1. [`flop_value_spot`]으로 플랍마다 스팟을 만들어 [`solve`](crate::solve)로 푼다.
//! 2. [`Solution::class_values`](crate::Solution::class_values)로 클래스 쌍마다의 값을 구한다.
//! 3. [`FlopValueTable::from_flops`]로 플랍들의 값을 모은다.
//!
//! [ADR 0004]: ../docs/adr/0004-postflop-value-for-preflop.md

use std::fmt;

use crate::card::Card;
use crate::class_values::ClassValues;
use crate::hand_class::HandClass;
use crate::preflop::{FlopEntry, FlopValueTable, PreflopFlop, PreflopPlayer};
use crate::range::Range;
use crate::solution::estimate;
use crate::spot::{Player, SpotConfig, SpotError};
use crate::table_game::{TableFlop, TableFlopReach};
use crate::tree::{BetSize, BetTree};

/// [`flop_value_spot`]으로 만든 스팟 하나에 허용하는 예상 메모리(바이트). 모든 콤보를 넣으면
/// 레인보우 플랍이 평소의 예산 6GiB를 넘을 수 있어 이 계산에만 더 허용한다.
pub const FLOP_VALUE_MEMORY_LIMIT: u64 = 10 << 30;

/// [`flop_value_spot`]에 넣는 최소 가중치의 기본값.
///
/// 레인지가 가장 좁은 10bb의 림프-3bb-콜(Ks7s2s)에서 쟀다. 0.0001이면 레인지에 있는 핸드의 EV가
/// 평균 0.009bb 바뀌고 0.00001이면 0.0014bb다. 콤보의 전략은 자기 가중치와 거의 상관없이 상대의
/// 레인지에 맞춰 수렴하므로, 이만큼 낮춰도 레인지에 없는 핸드가 덜 수렴하는 정도는 작다.
pub const DEFAULT_MIN_WEIGHT: f64 = 0.00001;

impl BetTree {
    /// 프리플랍의 가치를 구할 때 쓰는 줄인 벳 트리([ADR 0004]). 플랍 50%, 턴 75%, 리버 75%와
    /// 올인이고 나머지 규칙은 기본값과 같다.
    ///
    /// [ADR 0004]: ../docs/adr/0004-postflop-value-for-preflop.md
    pub fn reduced() -> BetTree {
        use BetSize::{AllIn, Pot};
        BetTree {
            flop: vec![Pot(0.5)],
            turn: vec![Pot(0.75)],
            river: vec![Pot(0.75), AllIn],
            ..BetTree::default()
        }
    }
}

/// 프리플랍의 가치를 구하려고 플랍 하나를 푸는 스팟을 만든다. 칩의 단위는 bb다.
///
/// `sb`와 `bb`는 클래스마다 `start`까지 올 확률(0~1)이고, [`FlopReach`](crate::FlopReach)의 것을
/// 그대로 넣을 수 있다. SB가 IP, BB가 OOP다. 레인지에 없는 핸드의 값도 알아야 하므로 `min_weight`보다
/// 작은 가중치는 `min_weight`로 올려 모든 콤보를 넣는다.
///
/// 벳 트리는 [`BetTree::reduced`]이고, 프리플랍에서 마지막으로 레이즈한 쪽을 앞 스트리트의
/// 공격자로 둔다. 풀이를 멈추는 조건과 스레드 수는 기본값이라 받은 뒤에 바꿀 수 있다. 예상 메모리가
/// [`FLOP_VALUE_MEMORY_LIMIT`]을 넘으면 오류다.
pub fn flop_value_spot(
    start: &PreflopFlop,
    sb: &[f64; HandClass::COUNT],
    bb: &[f64; HandClass::COUNT],
    flop: [Card; 3],
    min_weight: f64,
) -> Result<SpotConfig, FlopValueError> {
    // 0이면 레인지에서 빠지므로 `f32`로 줄인 뒤에도 0보다 커야 한다.
    if !(min_weight as f32 > 0.0 && min_weight <= 1.0) {
        return Err(FlopValueError::InvalidMinWeight(min_weight));
    }
    let range = |player, frequencies: &[f64; HandClass::COUNT]| {
        for class in HandClass::all() {
            let frequency = frequencies[class.index()];
            if !(0.0..=1.0).contains(&frequency) {
                return Err(FlopValueError::InvalidFrequency {
                    player,
                    hand_class: class,
                    frequency,
                });
            }
        }
        Ok(full_range(frequencies, min_weight))
    };
    within_memory(SpotConfig {
        board: flop.to_vec(),
        oop_range: range(PreflopPlayer::Bb, bb)?,
        ip_range: range(PreflopPlayer::Sb, sb)?,
        starting_pot: start.pot,
        effective_stack: start.effective_stack,
        previous_aggressor: match start.entry {
            FlopEntry::LimpCheck => None,
            FlopEntry::RaiseCall => Some(Player::Ip),
            FlopEntry::LimpRaiseCall | FlopEntry::ThreeBetCall => Some(Player::Oop),
        },
        bet_tree: BetTree::reduced(),
        ..SpotConfig::default()
    })
}

/// [`flop_value_spot`]과 같은 스팟을, 여러 명이 앉은 테이블에서 둘이 플랍을 보는 곳으로 만든다.
///
/// 폴드한 사람이 낸 칩은 팟에 들어간다. 폴드한 사람이 어떤 카드를 들었을지는 보지 않는다.
pub fn table_flop_spot(
    start: &TableFlop,
    reach: &TableFlopReach,
    flop: [Card; 3],
    min_weight: f64,
) -> Result<SpotConfig, FlopValueError> {
    if !(min_weight as f32 > 0.0 && min_weight <= 1.0) {
        return Err(FlopValueError::InvalidMinWeight(min_weight));
    }
    within_memory(SpotConfig {
        board: flop.to_vec(),
        oop_range: full_range(&reach.oop, min_weight),
        ip_range: full_range(&reach.ip, min_weight),
        starting_pot: start.pot,
        effective_stack: start.effective_stack,
        previous_aggressor: start.aggressor,
        bet_tree: BetTree::reduced(),
        ..SpotConfig::default()
    })
}

/// 모든 콤보를 적어도 `min_weight`로 넣은 레인지.
fn full_range(frequencies: &[f64; HandClass::COUNT], min_weight: f64) -> Range {
    Range::from_classes(|class| frequencies[class.index()].max(min_weight) as f32)
}

fn within_memory(config: SpotConfig) -> Result<SpotConfig, FlopValueError> {
    let memory_bytes = estimate(&config)
        .map_err(FlopValueError::Spot)?
        .memory_bytes;
    if memory_bytes > FLOP_VALUE_MEMORY_LIMIT {
        return Err(FlopValueError::OverMemoryLimit { memory_bytes });
    }
    Ok(config)
}

impl FlopValueTable {
    /// 플랍마다의 가중치와 값을 모은다. 클래스 쌍마다 `Σ 가중치·콤보 쌍 수·값 / Σ 가중치·콤보 쌍
    /// 수`다. IP를 SB, OOP를 BB로 보며, 어느 플레이어의 값으로 구한 것이든 받는다.
    ///
    /// 칩의 단위가 bb인 스팟이어야 한다. 가중치의 합은 1이 아니어도 된다.
    pub fn from_flops(flops: &[(f64, ClassValues)]) -> Result<FlopValueTable, FlopValueError> {
        for (index, (weight, values)) in flops.iter().enumerate() {
            if !(weight.is_finite() && *weight > 0.0) {
                return Err(FlopValueError::InvalidFlopWeight(*weight));
            }
            let first = &flops[0].1;
            if values.starting_pot() != first.starting_pot()
                || values.effective_stack() != first.effective_stack()
            {
                return Err(FlopValueError::DifferentChips { index });
            }
        }
        let average = |sb, bb| {
            let (mut sum, mut total) = (0.0, 0.0);
            for (index, (weight, values)) in flops.iter().enumerate() {
                let cell = values.get(sb, bb);
                if cell.pairs == 0 {
                    continue;
                }
                let missing = FlopValueError::MissingValue { index, sb, bb };
                let ev = cell.ev.ok_or(missing)?;
                let sb_value = match values.player() {
                    Player::Ip => ev,
                    Player::Oop => values.starting_pot() - ev,
                };
                let weight = weight * f64::from(cell.pairs);
                sum += weight * sb_value;
                total += weight;
            }
            if total > 0.0 {
                Ok(sum / total)
            } else {
                Err(FlopValueError::NoComboPairs { sb, bb })
            }
        };
        let mut error = None;
        let table = FlopValueTable::from_fn(|sb, bb| {
            average(sb, bb).unwrap_or_else(|found| {
                error.get_or_insert(found);
                f64::NAN
            })
        });
        match error {
            None => Ok(table),
            Some(error) => Err(error),
        }
    }
}

/// 가치표를 만드는 데 쓸 스팟이나 플랍들의 값이 잘못됐을 때의 오류. `index`는 0부터 센 플랍의
/// 순번이다.
#[derive(Clone, PartialEq, Debug)]
pub enum FlopValueError {
    /// 최소 가중치가 0보다 크고 1 이하인 수가 아니다.
    InvalidMinWeight(f64),
    /// 클래스별 빈도가 0~1이 아니다.
    InvalidFrequency {
        player: PreflopPlayer,
        hand_class: HandClass,
        frequency: f64,
    },
    /// 스팟의 나머지 설정이 잘못됐다.
    Spot(SpotError),
    /// 그래픽카드로 풀지 못했다.
    #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
    Gpu(crate::gpu::GpuError),
    /// 예상 메모리가 [`FLOP_VALUE_MEMORY_LIMIT`]을 넘는다.
    OverMemoryLimit { memory_bytes: u64 },
    /// 플랍의 가중치가 0보다 큰 유한한 수가 아니다.
    InvalidFlopWeight(f64),
    /// 시작 팟이나 유효 스택이 첫 플랍과 다르다.
    DifferentChips { index: usize },
    /// 이 플랍에서 나올 수 있는 쌍인데 시작 레인지에 없는 콤보가 있어 값이 없다.
    MissingValue {
        index: usize,
        sb: HandClass,
        bb: HandClass,
    },
    /// 어느 플랍에서도 나올 수 없는 쌍이라 값을 정할 수 없다.
    NoComboPairs { sb: HandClass, bb: HandClass },
}

impl fmt::Display for FlopValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlopValueError::InvalidMinWeight(value) => write!(
                f,
                "최소 가중치는 0보다 크고 1 이하인 수여야 합니다: {value}"
            ),
            FlopValueError::InvalidFrequency {
                player,
                hand_class,
                frequency,
            } => write!(
                f,
                "{player}의 {hand_class} 빈도는 0~1이어야 합니다: {frequency}"
            ),
            FlopValueError::Spot(error) => error.fmt(f),
            #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
            FlopValueError::Gpu(error) => error.fmt(f),
            FlopValueError::OverMemoryLimit { memory_bytes } => {
                let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
                write!(
                    f,
                    "예상 메모리 {:.1}GiB가 한도 {:.0}GiB를 넘습니다",
                    gib(*memory_bytes),
                    gib(FLOP_VALUE_MEMORY_LIMIT)
                )
            }
            FlopValueError::InvalidFlopWeight(value) => {
                write!(f, "플랍의 가중치는 0보다 큰 유한한 수여야 합니다: {value}")
            }
            FlopValueError::DifferentChips { index } => write!(
                f,
                "{}번째 플랍의 시작 팟이나 유효 스택이 첫 플랍과 다릅니다",
                index + 1
            ),
            FlopValueError::MissingValue { index, sb, bb } => write!(
                f,
                "{}번째 플랍에서 SB {sb}, BB {bb}의 콤보가 시작 레인지에 모두 있지 않아 값이 \
                 없습니다",
                index + 1
            ),
            FlopValueError::NoComboPairs { sb, bb } => write!(
                f,
                "SB {sb}, BB {bb}는 어느 플랍에서도 나올 수 없어 값을 정할 수 없습니다"
            ),
        }
    }
}

impl std::error::Error for FlopValueError {}
