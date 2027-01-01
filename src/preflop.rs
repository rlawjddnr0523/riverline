//! 플랍 이후의 가치표를 받아 2인 프리플랍 게임을 평가하고 푼다.
//!
//! 스몰 블라인드(SB, 0.5bb)는 폴드, 림프, 레이즈, 올인을, 빅 블라인드(BB, 1bb)는 그에 대한 답을
//! 고른다. 앤티는 없고 두 플레이어의 시작 스택은 같다. 결정 노드의 구성은 [`PreflopActions`]에
//! 있다. 플랍이 깔리면 프리플랍 게임은 끝나고, 그 뒤의 가치는 [`FlopValues`]에서 읽는다. 올인하고
//! 콜한 값만은 가치표가 아니라 [`all_in_matchup`]으로 정확히 구한다.
//!
//! 전략은 핸드 클래스 169종마다의 빈도다. 두 플레이어의 클래스 쌍에는 카드가 겹치지 않는 콤보 쌍의
//! 수를 가중치로 둔다.
//!
//! # 값의 기준
//!
//! EV는 모두 핸드를 시작할 때(블라인드를 내기 전)의 칩을 0으로 둔 손익(bb)이다. 가치표의 값만은
//! 포스트플랍 결과처럼 "지금 폴드하면 0"이 기준이라, 그때까지 낸 칩을 빼서 손익으로 바꾼다.
//!
//! 가치표의 두 플레이어 값은 더하면 팟이다. 그래서 가치표를 고정한 프리플랍은 2인 제로섬 게임이고
//! DCFR의 평균 전략이 내시 균형으로 수렴한다.

use std::fmt;
use std::time::{Duration, Instant};

use crate::all_in::all_in_matchup;
use crate::dcfr::Discount;
use crate::hand_class::HandClass;
use crate::push_fold::{BIG_BLIND, CHECK_INTERVAL, MAX_STARTING_STACK, SMALL_BLIND, STARTING_POT};

const CLASSES: usize = HandClass::COUNT;
/// 전략의 빈도 합이 1에서 벗어나도 되는 폭. 이보다 크면 제로섬이 깨진다.
const FREQUENCY_SUM_TOLERANCE: f64 = 1e-9;

/// 핸드 클래스마다 값 하나. 순서는 [`HandClass::index`]다.
pub(crate) type PerClass = [f64; CLASSES];
/// 상대의 클래스, 자기 클래스 순의 행렬. 상대의 레인지로 가중합하기 좋은 순서다.
pub(crate) type Matrix = Vec<PerClass>;

/// 프리플랍의 두 플레이어. 플랍 이후에는 BB가 OOP, SB가 IP다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreflopPlayer {
    Sb,
    Bb,
}

/// `sb` 또는 `bb`.
impl fmt::Display for PreflopPlayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PreflopPlayer::Sb => "sb",
            PreflopPlayer::Bb => "bb",
        })
    }
}

/// 프리플랍의 행동.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PreflopAction {
    Fold,
    /// 림프를 받은 BB가 더 걸지 않고 플랍을 본다.
    Check,
    Limp,
    Call,
    /// 이번 핸드에서 낸 칩의 합이 이만큼(bb)이 되도록 올린다.
    RaiseTo(f64),
    AllIn,
}

/// 액션 경로에 쓰는 표기. 레이즈는 `raise2bb` 꼴이다. 포스트플랍의 크기는 팟 대비 비율이라 단위를
/// 붙여 구분한다.
impl fmt::Display for PreflopAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PreflopAction::Fold => f.write_str("fold"),
            PreflopAction::Check => f.write_str("check"),
            PreflopAction::Limp => f.write_str("limp"),
            PreflopAction::Call => f.write_str("call"),
            PreflopAction::RaiseTo(size) => write!(f, "raise{size}bb"),
            PreflopAction::AllIn => f.write_str("allin"),
        }
    }
}

/// 올인이 아닌 레이즈를 받은 쪽이 폴드 말고 할 수 있는 행동.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RaiseResponse {
    pub call: bool,
    pub all_in: bool,
}

/// 게임에서 허용하는 행동과 레이즈 크기.
///
/// 폴드, 림프를 받은 BB의 체크, 올인에 대한 콜은 언제나 있다. 크기는 [`PreflopAction::RaiseTo`]와
/// 같은 뜻이고 `None`이면 그 레이즈를 뺀다. 림프나 레이즈의 크기가 시작 스택 이상이면 올인과 겹치므로
/// 게임에서 뺀다.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopActions {
    /// SB의 첫 결정에서 림프.
    pub limp: bool,
    /// SB의 첫 결정에서 레이즈.
    pub open_raise: Option<f64>,
    /// SB의 첫 결정에서 올인.
    pub open_all_in: bool,
    /// 림프를 받은 BB의 레이즈.
    pub limp_raise: Option<f64>,
    /// 림프를 받은 BB의 올인.
    pub limp_all_in: bool,
    /// `limp_raise`를 받은 SB.
    pub versus_limp_raise: RaiseResponse,
    /// `open_raise`를 받은 BB의 3벳.
    pub three_bet: Option<f64>,
    /// `open_raise`를 받은 BB의 나머지 행동.
    pub versus_open_raise: RaiseResponse,
    /// `three_bet`을 받은 SB.
    pub versus_three_bet: RaiseResponse,
}

impl PreflopActions {
    /// 올인과 폴드만 허용한다. 올인·폴드 게임과 같다.
    pub fn all_in_or_fold() -> PreflopActions {
        let none = RaiseResponse {
            call: false,
            all_in: false,
        };
        PreflopActions {
            limp: false,
            open_raise: None,
            open_all_in: true,
            limp_raise: None,
            limp_all_in: false,
            versus_limp_raise: none,
            three_bet: None,
            versus_open_raise: none,
            versus_three_bet: none,
        }
    }

    /// 시작 스택과 레이즈 크기가 쓸 수 있는 값인지 확인한다.
    pub(crate) fn check(&self, starting_stack: f64) -> Result<(), PreflopError> {
        if !(BIG_BLIND..=MAX_STARTING_STACK).contains(&starting_stack) {
            return Err(PreflopError::InvalidStartingStack(starting_stack));
        }
        // 3벳은 첫 레이즈가 없으면 쓰이지 않는다.
        let three_bet = self.open_raise.and(self.three_bet);
        for (size, current_bet) in [
            (self.open_raise, BIG_BLIND),
            (self.limp_raise, BIG_BLIND),
            (three_bet, self.open_raise.unwrap_or(BIG_BLIND)),
        ] {
            if let Some(size) = size
                && (size.is_nan() || size <= current_bet)
            {
                return Err(PreflopError::InvalidRaiseSize { size, current_bet });
            }
        }
        Ok(())
    }
}

/// `docs/plan.md`의 3단계에서 정한 게임. 첫 레이즈 2bb, 3벳 6bb, 림프에 대한 레이즈 3bb이고 모든
/// 행동을 허용한다.
impl Default for PreflopActions {
    fn default() -> PreflopActions {
        let any = RaiseResponse {
            call: true,
            all_in: true,
        };
        PreflopActions {
            limp: true,
            open_raise: Some(2.0),
            open_all_in: true,
            limp_raise: Some(3.0),
            limp_all_in: true,
            versus_limp_raise: any,
            three_bet: Some(6.0),
            versus_open_raise: any,
            versus_three_bet: any,
        }
    }
}

/// 올인하지 않고 플랍에 이르는 네 가지 길.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FlopEntry {
    /// 림프에 BB가 체크.
    LimpCheck,
    /// 림프에 BB가 레이즈하고 SB가 콜.
    LimpRaiseCall,
    /// 첫 레이즈에 BB가 콜.
    RaiseCall,
    /// 3벳에 SB가 콜.
    ThreeBetCall,
}

impl FlopEntry {
    pub const ALL: [FlopEntry; 4] = [
        FlopEntry::LimpCheck,
        FlopEntry::LimpRaiseCall,
        FlopEntry::RaiseCall,
        FlopEntry::ThreeBetCall,
    ];
}

/// 크기를 뺀 액션 경로. 크기까지 적은 것은 [`PreflopFlop::path`]에 있다.
impl fmt::Display for FlopEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FlopEntry::LimpCheck => "limp/check",
            FlopEntry::LimpRaiseCall => "limp/raise/call",
            FlopEntry::RaiseCall => "raise/call",
            FlopEntry::ThreeBetCall => "raise/raise/call",
        })
    }
}

/// 게임에서 플랍이 깔리는 지점 하나. 포스트플랍 스팟의 시작 팟과 유효 스택을 알려 준다.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopFlop {
    pub entry: FlopEntry,
    /// 액션 경로. 예: `raise2bb/call`.
    pub path: String,
    /// 플랍을 시작할 때의 팟(bb). 두 플레이어가 절반씩 냈다.
    pub pot: f64,
    /// 플랍을 시작할 때 남은 스택(bb).
    pub effective_stack: f64,
}

/// 게임의 결정 노드 하나.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopDecision {
    /// 액션 경로. 첫 결정은 빈 문자열이다. 예: `raise2bb/raise6bb`.
    pub path: String,
    pub player: PreflopPlayer,
    /// 할 수 있는 행동. 전략과 EV도 이 순서다.
    pub actions: Vec<PreflopAction>,
}

/// 플랍 하나의 시작부터 끝까지 SB가 가져오는 칩의 기댓값(bb)을 클래스 쌍마다 적은 표.
///
/// 포스트플랍 결과의 EV와 같이 플랍을 시작할 때 바로 폴드하면 0인 기준이고, 그때까지 낸 칩은 빼지
/// 않는다. BB의 값은 팟에서 이 값을 뺀 것이다. 플랍 이후에 더 거는 칩이 있어 0보다 작거나 팟보다
/// 클 수 있다. 플랍과 두 플레이어의 콤보는 카드가 겹치지 않는 경우 전체의 평균이어야 한다.
#[derive(Clone, PartialEq, Debug)]
pub struct FlopValueTable {
    /// SB의 클래스, BB의 클래스 순.
    sb_values: Vec<PerClass>,
}

impl FlopValueTable {
    /// `sb_value(SB의 클래스, BB의 클래스)`로 표를 채운다.
    pub fn from_fn(mut sb_value: impl FnMut(HandClass, HandClass) -> f64) -> FlopValueTable {
        let sb_values = HandClass::all()
            .map(|sb| {
                let mut row = [0.0; CLASSES];
                for bb in HandClass::all() {
                    row[bb.index()] = sb_value(sb, bb);
                }
                row
            })
            .collect();
        FlopValueTable { sb_values }
    }

    pub fn sb_value(&self, sb: HandClass, bb: HandClass) -> f64 {
        self.sb_values[sb.index()][bb.index()]
    }
}

/// 플랍에 이르는 길마다의 가치표. 게임에 없는 길은 비워도 된다.
///
/// 표는 게임의 팟과 유효 스택에 맞춰 만든 것이어야 한다. 다른 스택의 표를 넣어도 알아채지 못한다.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FlopValues {
    /// 순서는 [`FlopEntry::ALL`]이다.
    tables: [Option<FlopValueTable>; FlopEntry::ALL.len()],
}

impl FlopValues {
    pub fn new() -> FlopValues {
        FlopValues::default()
    }

    /// 이미 있던 표는 바꾼다.
    pub fn insert(&mut self, entry: FlopEntry, table: FlopValueTable) {
        self.tables[entry as usize] = Some(table);
    }

    pub fn get(&self, entry: FlopEntry) -> Option<&FlopValueTable> {
        self.tables[entry as usize].as_ref()
    }
}

/// 두 플레이어의 전략.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopStrategy {
    /// 결정, 행동, 핸드 클래스 순의 빈도(0~1). 결정과 행동의 순서는 [`PreflopGame::decisions`]와
    /// 같고, 한 클래스의 빈도는 행동 전체를 더하면 1이다.
    pub frequencies: Vec<Vec<[f64; HandClass::COUNT]>>,
}

/// 결정 하나에서 계산한 값.
#[derive(Clone, PartialEq, Debug)]
pub struct DecisionValues {
    /// 핸드 하나에서 이 결정에 이를 확률.
    pub reach: f64,
    /// 결정하는 플레이어가 그 클래스를 받고 이 결정에 이를 확률. 모두 더하면 `reach`다. 클래스별
    /// 값의 평균을 낼 때 가중치로 쓴다.
    pub class_reach: [f64; HandClass::COUNT],
    /// 이 결정에 이르렀을 때 행동마다의 평균 빈도. `reach`가 0이면 모두 0이다.
    pub average_frequencies: Vec<f64>,
    /// 이 결정에 이르렀을 때 행동마다의 EV. 그 뒤로는 두 플레이어 모두 주어진 전략을 쓴다.
    ///
    /// 핸드를 시작할 때의 칩을 0으로 둔 손익(bb)이다. 상대가 그 클래스를 상대로 이 결정까지 오는
    /// 일이 없으면 `None`이다.
    ///
    /// 풀이 결과에서 거의 하지 않는 행동은, 그 뒤의 자기 전략이 덜 수렴해 최선으로 이어 갈 때보다
    /// EV가 낮게 나올 수 있다. 그 행동의 빈도가 0에 가까워 평균 손익과 exploitability에는 영향이
    /// 거의 없다.
    pub action_evs: Vec<[Option<f64>; HandClass::COUNT]>,
}

/// 플랍 하나에 이르는 빈도.
#[derive(Clone, PartialEq, Debug)]
pub struct FlopReach {
    /// 핸드 하나에서 이 플랍에 이를 확률.
    pub reach: f64,
    /// 클래스마다 SB가 자기 행동으로 이 플랍까지 올 확률(0~1). 포스트플랍 스팟에서 IP의 시작
    /// 레인지다.
    pub sb: [f64; HandClass::COUNT],
    /// 클래스마다 BB가 자기 행동으로 이 플랍까지 올 확률(0~1). 포스트플랍 스팟에서 OOP의 시작
    /// 레인지다.
    pub bb: [f64; HandClass::COUNT],
}

/// 한 전략을 한 가치표에서 계산한 값.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopValues {
    /// 순서는 [`PreflopGame::decisions`]와 같다.
    pub decisions: Vec<DecisionValues>,
    /// 순서는 [`PreflopGame::flops`]와 같다.
    pub flops: Vec<FlopReach>,
    /// 두 플레이어가 주어진 전략을 쓸 때 SB의 평균 손익(bb). 모든 콤보 쌍의 확률이 같다.
    pub sb_average_ev: f64,
    /// 같은 때 BB의 평균 손익. BB의 시점에서 따로 더한 값이다.
    pub bb_average_ev: f64,
    /// BB가 주어진 전략을 쓸 때 SB가 best response로 얻는 평균 손익.
    pub sb_best_response_ev: f64,
    /// SB가 주어진 전략을 쓸 때 BB가 best response로 얻는 평균 손익.
    pub bb_best_response_ev: f64,
    /// 시작 팟(1.5bb) 대비 비율. [`PushFoldValues::exploitability`](crate::PushFoldValues::exploitability)와 같은 정의다.
    ///
    /// 가치표를 고정한 게임에서의 값이다. 플랍 이후의 전략을 공략해 더 얻는 양은 들어 있지 않다.
    pub exploitability: f64,
}

/// 풀이를 멈추는 조건.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopSolveConfig {
    /// 이 값 이하가 되면 멈춘다. 시작 팟(1.5bb) 대비 비율이다.
    pub target_exploitability: f64,
    pub max_iterations: u32,
}

/// 목표가 0.05%이면 빈도가 덜 수렴해, 가장 많이 하는 행동이 균형과 다른 핸드 클래스가 여럿 남는다.
/// 0.0001%까지 풀어도 한 스택에 1초가 안 걸리므로 낮게 둔다.
impl Default for PreflopSolveConfig {
    fn default() -> PreflopSolveConfig {
        PreflopSolveConfig {
            target_exploitability: 1e-6,
            max_iterations: 20_000,
        }
    }
}

/// [`PreflopGame::solve_smoothed`]가 멈추는 갈림. 한 결정에 이른 핸드들의 빈도가 평균 이만큼 덜
/// 맞는 것까지 받아들인다.
const SMOOTHED_TOLERANCE: f64 = 1e-4;
const SMOOTHED_MAX_STEPS: u32 = 50_000;
const SMOOTHED_FIRST_STEP: f64 = 0.3;
/// 한 번에 옮기는 폭이 `s`이면 이 값을 `s`로 나눈 만큼 걸은 뒤 폭을 반으로 줄인다. 폭이 `s`일 때
/// 갈림은 한 걸음에 `1 - s`배로 줄어, 이만큼이면 1억 분의 1 아래가 된다. 갈림이 잠시 줄지 않는다고
/// 바로 폭을 줄이면, 거의 오지 않는 결정이 자리를 잡기 전에 폭이 0에 가까워져 멈춘다.
const SMOOTHED_HOLD: f64 = 20.0;
/// 다듬은 전략에서 가장 드문 행동의 빈도. 모든 결정에 이르게 해 EV를 언제나 알 수 있다.
const SMOOTHED_FLOOR: f64 = 1e-12;

/// 풀이 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct PreflopSolution {
    /// [`solve`](PreflopGame::solve)는 DCFR의 평균 전략,
    /// [`solve_smoothed`](PreflopGame::solve_smoothed)는 다듬은 전략이다.
    pub strategy: PreflopStrategy,
    /// `strategy`에서 계산한 값.
    pub values: PreflopValues,
    /// 멈출 때까지 돈 반복 횟수.
    pub iterations: u32,
    /// 총 풀이 시간.
    pub solve_time: Duration,
}

/// 프리플랍 게임의 설정, 가치표, 전략이 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Debug)]
pub enum PreflopError {
    InvalidStartingStack(f64),
    /// 레이즈가 그때까지의 벳보다 크지 않다.
    InvalidRaiseSize {
        size: f64,
        current_bet: f64,
    },
    InvalidOopFactor(f64),
    /// 앉은 사람 수가 3~9명이 아니다.
    InvalidPlayers(usize),
    /// 앤티가 음수이거나, 내고 나면 빅 블라인드를 낼 수 없다.
    InvalidAnte(f64),
    /// 테이블 게임의 플랍 가치표에 유한하지 않은 값이 있다.
    InvalidTableFlopValue {
        path: String,
        ip: HandClass,
        oop: HandClass,
    },
    InvalidTargetExploitability(f64),
    ZeroMaxIterations,
    /// 다듬는 정도가 0보다 큰 유한한 수가 아니다.
    InvalidTemperature(f64),
    /// 다듬은 전략이 정한 걸음 안에 자리를 잡지 못했다.
    SmoothingDidNotSettle,
    /// 게임에서 플랍에 이르는 길인데 가치표가 없다.
    MissingFlopValues(FlopEntry),
    /// 가치표의 값이 유한한 수가 아니다.
    InvalidFlopValue {
        entry: FlopEntry,
        sb: HandClass,
        bb: HandClass,
        value: f64,
    },
    /// 전략의 결정이나 행동의 수가 게임과 다르다.
    StrategyShapeMismatch,
    /// 한 결정의 빈도가 0~1이 아니거나 더해서 1이 아니다.
    InvalidFrequencies {
        path: String,
        hand_class: HandClass,
    },
}

impl fmt::Display for PreflopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PreflopError::InvalidStartingStack(value) => write!(
                f,
                "시작 스택은 빅 블라인드인 {BIG_BLIND}bb 이상 {MAX_STARTING_STACK}bb 이하여야 \
                 합니다: {value}"
            ),
            PreflopError::InvalidRaiseSize { size, current_bet } => write!(
                f,
                "레이즈 크기는 그때까지의 벳인 {current_bet}bb보다 커야 합니다: {size}"
            ),
            PreflopError::InvalidPlayers(value) => {
                write!(f, "앉은 사람 수는 3~9명이어야 합니다: {value}")
            }
            PreflopError::InvalidAnte(value) => write!(
                f,
                "앤티는 0bb 이상이고, 내고도 빅 블라인드만큼은 남아야 합니다: {value}"
            ),
            PreflopError::InvalidTableFlopValue { path, ip, oop } => write!(
                f,
                "{path} 플랍의 가치표에 유한하지 않은 값이 있습니다: IP {ip}, OOP {oop}"
            ),
            PreflopError::InvalidOopFactor(value) => {
                write!(f, "OOP 보정값은 0보다 큰 유한한 수여야 합니다: {value}")
            }
            PreflopError::InvalidTargetExploitability(value) => {
                write!(f, "목표 exploitability는 0 이상이어야 합니다: {value}")
            }
            PreflopError::ZeroMaxIterations => f.write_str("최대 반복 횟수는 1 이상이어야 합니다"),
            PreflopError::InvalidTemperature(value) => {
                write!(f, "다듬는 정도(bb)는 0보다 커야 합니다: {value}")
            }
            PreflopError::SmoothingDidNotSettle => f.write_str(
                "다듬은 전략이 자리를 잡지 못했습니다. 다듬는 정도를 키우면 더 쉽게 자리를 잡습니다",
            ),
            PreflopError::MissingFlopValues(entry) => {
                write!(f, "{entry} 플랍의 가치표가 없습니다")
            }
            PreflopError::InvalidFlopValue {
                entry,
                sb,
                bb,
                value,
            } => write!(
                f,
                "{entry} 플랍의 가치표에서 SB {sb}, BB {bb}의 값이 유한한 수가 아닙니다: {value}"
            ),
            PreflopError::StrategyShapeMismatch => {
                f.write_str("전략의 결정이나 행동의 수가 게임과 다릅니다")
            }
            PreflopError::InvalidFrequencies { path, hand_class } => write!(
                f,
                "'{path}' 결정에서 {hand_class}의 빈도는 0~1이고 더해서 1이어야 합니다"
            ),
        }
    }
}

impl std::error::Error for PreflopError {}

/// 시작 스택과 허용하는 행동으로 정해지는 프리플랍 게임.
///
/// 플랍 이후의 가치는 게임에 들어 있지 않다. 같은 게임을 여러 가치표로 풀거나, 한 가치표로 구한
/// 전략을 다른 가치표에서 평가할 수 있다.
pub struct PreflopGame {
    starting_stack: f64,
    /// 부모가 자식보다 앞에 온다. 0번이 SB의 첫 결정이다.
    decisions: Vec<PreflopDecision>,
    /// `decisions`의 행동마다 이어지는 곳.
    next: Vec<Vec<Next>>,
    flops: Vec<PreflopFlop>,
    /// 카드가 겹치지 않는 콤보 쌍의 수. 두 클래스의 순서를 바꿔도 같다.
    pairs: Matrix,
    pair_total: f64,
    /// `pairs`에 올인하고 콜했을 때 자기 손익을 곱한 값. 두 플레이어가 같은 표를 자기 시점으로
    /// 읽는다.
    all_in: Matrix,
}

/// 행동 하나를 한 뒤에 이어지는 곳. 번호는 [`PreflopGame`]의 목록에서의 위치다.
#[derive(Clone, Copy)]
enum Next {
    Decision(usize),
    Fold { player: PreflopPlayer, loss: f64 },
    Flop(usize),
    AllInCalled,
}

/// 번호와 액션 경로를 붙이기 전의 게임 트리.
enum Branch {
    Decision(PreflopPlayer, Vec<(PreflopAction, Branch)>),
    /// `loss`는 폴드하는 플레이어가 그때까지 낸 칩이다.
    Fold {
        player: PreflopPlayer,
        loss: f64,
    },
    /// 두 플레이어가 `bet`씩 내고 플랍을 본다.
    Flop {
        entry: FlopEntry,
        bet: f64,
    },
    AllInCalled,
}

impl PreflopGame {
    /// [`equity_flop_values`](PreflopGame::equity_flop_values)에 넣는 보정값의 기본값. 정답표에 맞춘
    /// 값이 아니라 어림이며, 대표 플랍을 풀어 가치표를 고치기 전의 출발점에만 쓴다.
    pub const DEFAULT_OOP_FACTOR: f64 = 0.85;

    pub fn new(starting_stack: f64, actions: &PreflopActions) -> Result<PreflopGame, PreflopError> {
        actions.check(starting_stack)?;
        let mut pairs = vec![[0.0; CLASSES]; CLASSES];
        let mut all_in = vec![[0.0; CLASSES]; CLASSES];
        for own in HandClass::all() {
            for opponent in HandClass::all() {
                let matchup = all_in_matchup(own, opponent);
                let count = f64::from(matchup.combo_pairs);
                let profit = 2.0 * starting_stack * matchup.equity() - starting_stack;
                pairs[opponent.index()][own.index()] = count;
                all_in[opponent.index()][own.index()] = count * profit;
            }
        }
        let mut game = PreflopGame {
            starting_stack,
            decisions: Vec::new(),
            next: Vec::new(),
            flops: Vec::new(),
            pair_total: pairs.iter().flatten().sum(),
            pairs,
            all_in,
        };
        game.add(first_decision(starting_stack, actions), String::new());
        Ok(game)
    }

    fn add(&mut self, branch: Branch, path: String) -> Next {
        match branch {
            Branch::Decision(player, options) => {
                let index = self.decisions.len();
                self.decisions.push(PreflopDecision {
                    path: path.clone(),
                    player,
                    actions: options.iter().map(|&(action, _)| action).collect(),
                });
                self.next.push(Vec::new());
                for (action, branch) in options {
                    let path = if path.is_empty() {
                        action.to_string()
                    } else {
                        format!("{path}/{action}")
                    };
                    let next = self.add(branch, path);
                    self.next[index].push(next);
                }
                Next::Decision(index)
            }
            Branch::Fold { player, loss } => Next::Fold { player, loss },
            Branch::Flop { entry, bet } => {
                self.flops.push(PreflopFlop {
                    entry,
                    path,
                    pot: 2.0 * bet,
                    effective_stack: self.starting_stack - bet,
                });
                Next::Flop(self.flops.len() - 1)
            }
            Branch::AllInCalled => Next::AllInCalled,
        }
    }

    pub fn starting_stack(&self) -> f64 {
        self.starting_stack
    }

    /// 결정 노드 전체. 앞의 결정이 뒤의 결정보다 먼저 온다.
    pub fn decisions(&self) -> &[PreflopDecision] {
        &self.decisions
    }

    /// 이 게임에서 플랍이 깔리는 지점 전체. 풀거나 평가하려면 모두 가치표가 있어야 한다.
    pub fn flops(&self) -> &[PreflopFlop] {
        &self.flops
    }

    /// 에퀴티로 어림한 플랍 이후의 가치.
    ///
    /// 대표 플랍을 풀기 전의 출발값이다(ADR 0004). 팟을 에퀴티 비율로 나누되, 먼저 행동하는
    /// OOP(BB)의 에퀴티에 `oop_factor`를 곱해 불리하게 한다. 플랍 이후의 베팅을 풀지 않았으므로 이
    /// 값으로 구한 전략도 어림이다.
    ///
    /// ```text
    /// BB의 몫 = 팟 × r·e_bb / (r·e_bb + e_sb)
    /// ```
    pub fn equity_flop_values(&self, oop_factor: f64) -> Result<FlopValues, PreflopError> {
        if !(oop_factor.is_finite() && oop_factor > 0.0) {
            return Err(PreflopError::InvalidOopFactor(oop_factor));
        }
        let mut values = FlopValues::new();
        for flop in &self.flops {
            let table = FlopValueTable::from_fn(|sb, bb| {
                let equity = all_in_matchup(sb, bb).equity();
                flop.pot * equity / (equity + oop_factor * (1.0 - equity))
            });
            values.insert(flop.entry, table);
        }
        Ok(values)
    }

    /// `flop_values`를 고정하고 DCFR로 푼다. 목표 exploitability 이하가 되거나 최대 반복 횟수에
    /// 닿으면 멈춘다. 목표에 닿았는지는 결과의 exploitability로 확인한다.
    pub fn solve(
        &self,
        flop_values: &FlopValues,
        config: &PreflopSolveConfig,
    ) -> Result<PreflopSolution, PreflopError> {
        let started = Instant::now();
        let target = config.target_exploitability;
        if !(target.is_finite() && target >= 0.0) {
            return Err(PreflopError::InvalidTargetExploitability(target));
        }
        if config.max_iterations == 0 {
            return Err(PreflopError::ZeroMaxIterations);
        }
        let sides = self.sides(flop_values)?;

        let mut totals: Vec<Totals> = self
            .decisions
            .iter()
            .map(|decision| Totals::new(decision.actions.len()))
            .collect();
        let mut iterations = 0;
        loop {
            iterations += 1;
            let discount = Discount::at(iterations);
            // BB는 방금 갱신한 SB의 전략을 상대한다. 포스트플랍 풀이도 이 순서다.
            for side in &sides {
                side.update(
                    Next::Decision(0),
                    discount,
                    &mut totals,
                    &[1.0; CLASSES],
                    &[1.0; CLASSES],
                );
            }

            let is_last = iterations == config.max_iterations;
            if is_last || iterations % CHECK_INTERVAL == 0 {
                let strategy = PreflopStrategy {
                    frequencies: totals.iter().map(|t| proportions(&t.strategy)).collect(),
                };
                let values = self.measure(&sides, &strategy);
                if is_last || values.exploitability <= target {
                    return Ok(PreflopSolution {
                        strategy,
                        values,
                        iterations,
                        solve_time: started.elapsed(),
                    });
                }
            }
        }
    }

    /// `flop_values`를 고정하고, EV가 거의 같은 행동을 섞는 전략으로 푼다.
    ///
    /// 균형 전략은 EV가 거의 같은 행동 사이에서 가치표가 조금만 달라져도 뒤집힌다. 여기서는 결정마다
    /// 행동의 빈도를 `exp(EV / temperature)`에 비례하게 해, 가치표가 조금 바뀌면 전략도 조금만
    /// 바뀐다. EV가 `temperature`(bb)만큼 낮은 행동은 가장 좋은 행동의 약 37%, 다섯 배 낮은 행동은
    /// 1% 미만으로 한다. 두 플레이어가 서로의 이런 전략에 맞춘 상태(logit quantal response
    /// equilibrium)를 구하며, 같은 가치표에서는 언제나 같은 답이 나온다.
    ///
    /// 그 대신 균형보다 조금 더 공략당한다. 얼마나인지는 결과의 exploitability에 나온다.
    pub fn solve_smoothed(
        &self,
        flop_values: &FlopValues,
        temperature: f64,
    ) -> Result<PreflopSolution, PreflopError> {
        let started = Instant::now();
        if !(temperature.is_finite() && temperature > 0.0) {
            return Err(PreflopError::InvalidTemperature(temperature));
        }
        let sides = self.sides(flop_values)?;
        let mut strategy = PreflopStrategy {
            frequencies: self
                .decisions
                .iter()
                .map(|d| vec![[1.0 / d.actions.len() as f64; CLASSES]; d.actions.len()])
                .collect(),
        };
        let mut step = SMOOTHED_FIRST_STEP;
        let mut held = 0.0;
        for iterations in 1..=SMOOTHED_MAX_STEPS {
            let values = self.measure(&sides, &strategy);
            let reply = smoothed_reply(&values, temperature);
            let gap = widest_gap(&values, &strategy, &reply);
            if gap <= SMOOTHED_TOLERANCE {
                return Ok(PreflopSolution {
                    strategy,
                    values,
                    iterations,
                    solve_time: started.elapsed(),
                });
            }
            held += step;
            if held > SMOOTHED_HOLD {
                (step, held) = (step / 2.0, 0.0);
            }
            // 지금의 답으로 바로 옮기면 두 플레이어가 서로를 쫓아 돈다. 조금 앞을 내다본 곳에서 구한
            // 답으로 옮기면 돌지 않고 모인다(extragradient).
            let ahead = toward(&strategy, &reply, step);
            let reply = smoothed_reply(&self.measure(&sides, &ahead), temperature);
            strategy = toward(&strategy, &reply, step);
        }
        Err(PreflopError::SmoothingDidNotSettle)
    }

    /// 풀이와 상관없이, 주어진 전략을 주어진 가치표에서 평가한다.
    pub fn evaluate(
        &self,
        flop_values: &FlopValues,
        strategy: &PreflopStrategy,
    ) -> Result<PreflopValues, PreflopError> {
        self.check(strategy)?;
        Ok(self.measure(&self.sides(flop_values)?, strategy))
    }

    fn check(&self, strategy: &PreflopStrategy) -> Result<(), PreflopError> {
        let given = &strategy.frequencies;
        let widths = self.decisions.iter().map(|d| d.actions.len());
        if !widths.eq(given.iter().map(Vec::len)) {
            return Err(PreflopError::StrategyShapeMismatch);
        }
        for (decision, frequencies) in self.decisions.iter().zip(given) {
            for hand_class in HandClass::all() {
                let of_class = || frequencies.iter().map(|action| action[hand_class.index()]);
                let sum: f64 = of_class().sum();
                if !of_class().all(|frequency| (0.0..=1.0).contains(&frequency))
                    || (sum - 1.0).abs() > FREQUENCY_SUM_TOLERANCE
                {
                    return Err(PreflopError::InvalidFrequencies {
                        path: decision.path.clone(),
                        hand_class,
                    });
                }
            }
        }
        Ok(())
    }

    /// SB와 BB 순.
    fn sides(&self, flop_values: &FlopValues) -> Result<[Side<'_>; 2], PreflopError> {
        let mut sb_flops = Vec::with_capacity(self.flops.len());
        let mut bb_flops = Vec::with_capacity(self.flops.len());
        for &PreflopFlop { entry, pot, .. } in &self.flops {
            let table = flop_values
                .get(entry)
                .ok_or(PreflopError::MissingFlopValues(entry))?;
            let paid = pot / 2.0;
            let mut for_sb = vec![[0.0; CLASSES]; CLASSES];
            let mut for_bb = vec![[0.0; CLASSES]; CLASSES];
            for sb in HandClass::all() {
                for bb in HandClass::all() {
                    let value = table.sb_value(sb, bb);
                    if !value.is_finite() {
                        return Err(PreflopError::InvalidFlopValue {
                            entry,
                            sb,
                            bb,
                            value,
                        });
                    }
                    let (a, b) = (sb.index(), bb.index());
                    let pairs = self.pairs[a][b];
                    for_sb[b][a] = pairs * (value - paid);
                    for_bb[a][b] = pairs * ((pot - value) - paid);
                }
            }
            sb_flops.push(for_sb);
            bb_flops.push(for_bb);
        }
        Ok(
            [(PreflopPlayer::Sb, sb_flops), (PreflopPlayer::Bb, bb_flops)].map(|(hero, flops)| {
                Side {
                    game: self,
                    hero,
                    flops,
                }
            }),
        )
    }

    fn measure(&self, sides: &[Side; 2], strategy: &PreflopStrategy) -> PreflopValues {
        let mut report = Report {
            strategy,
            decisions: vec![None; self.decisions.len()],
            flops: vec![None; self.flops.len()],
        };
        let [sb, bb] = sides.each_ref().map(|side| {
            let worth = side.measure(
                Next::Decision(0),
                &mut report,
                &[1.0; CLASSES],
                &[1.0; CLASSES],
            );
            let mean = |values: PerClass| values.iter().sum::<f64>() / self.pair_total;
            (mean(worth.average), mean(worth.best))
        });
        fn filled<T>(values: Vec<Option<T>>) -> Vec<T> {
            values
                .into_iter()
                .map(|value| value.expect("두 시점의 순회가 모든 노드를 지난다"))
                .collect()
        }
        PreflopValues {
            decisions: filled(report.decisions),
            flops: filled(report.flops),
            sb_average_ev: sb.0,
            bb_average_ev: bb.0,
            sb_best_response_ev: sb.1,
            bb_best_response_ev: bb.1,
            exploitability: (sb.1 + bb.1) / 2.0 / STARTING_POT,
        }
    }
}

/// SB의 첫 결정부터의 트리.
fn first_decision(stack: f64, actions: &PreflopActions) -> Branch {
    use PreflopAction::{AllIn, Call, Check, Fold, Limp, RaiseTo};
    use PreflopPlayer::{Bb, Sb};

    let below_all_in = |size: Option<f64>| size.filter(|&size| size < stack);
    // `loss`는 받은 플레이어가 이미 낸 칩이다.
    let versus_all_in = |player, loss| {
        let options = vec![
            (Fold, Branch::Fold { player, loss }),
            (Call, Branch::AllInCalled),
        ];
        Branch::Decision(player, options)
    };
    let versus_raise = |player, loss, raise, response: RaiseResponse, entry, reraise| {
        let mut options = vec![(Fold, Branch::Fold { player, loss })];
        if response.call {
            options.push((Call, Branch::Flop { entry, bet: raise }));
        }
        options.extend(reraise);
        if response.all_in {
            let raiser = if player == Sb { Bb } else { Sb };
            options.push((AllIn, versus_all_in(raiser, raise)));
        }
        Branch::Decision(player, options)
    };

    let mut first = vec![(
        Fold,
        Branch::Fold {
            player: Sb,
            loss: SMALL_BLIND,
        },
    )];
    if actions.limp && BIG_BLIND < stack {
        let entry = FlopEntry::LimpCheck;
        let bet = BIG_BLIND;
        let mut options = vec![(Check, Branch::Flop { entry, bet })];
        if let Some(raise) = below_all_in(actions.limp_raise) {
            let response = actions.versus_limp_raise;
            let entry = FlopEntry::LimpRaiseCall;
            let next = versus_raise(Sb, BIG_BLIND, raise, response, entry, None);
            options.push((RaiseTo(raise), next));
        }
        if actions.limp_all_in {
            options.push((AllIn, versus_all_in(Sb, BIG_BLIND)));
        }
        first.push((Limp, Branch::Decision(Bb, options)));
    }
    if let Some(open) = below_all_in(actions.open_raise) {
        let three_bet = below_all_in(actions.three_bet).map(|raise| {
            let response = actions.versus_three_bet;
            let entry = FlopEntry::ThreeBetCall;
            let next = versus_raise(Sb, open, raise, response, entry, None);
            (RaiseTo(raise), next)
        });
        let response = actions.versus_open_raise;
        let entry = FlopEntry::RaiseCall;
        let next = versus_raise(Bb, BIG_BLIND, open, response, entry, three_bet);
        first.push((RaiseTo(open), next));
    }
    if actions.open_all_in {
        first.push((AllIn, versus_all_in(Bb, BIG_BLIND)));
    }
    Branch::Decision(Sb, first)
}

/// 가치표를 정한 게임을 한 플레이어(`hero`)의 시점에서 본 것.
///
/// 아래 순회의 값은 모두 counterfactual value다. `hero`의 클래스마다, 상대의 클래스별 도달 확률과
/// 콤보 쌍의 수로 가중한 손익의 합이며 자기 도달 확률은 곱하지 않는다.
struct Side<'a> {
    game: &'a PreflopGame,
    hero: PreflopPlayer,
    /// 플랍마다 콤보 쌍의 수에 `hero`의 손익을 곱한 값.
    flops: Vec<Matrix>,
}

/// 결정 하나의 누적값. 행동, 클래스 순이다.
pub(crate) struct Totals {
    pub(crate) regrets: Vec<PerClass>,
    pub(crate) strategy: Vec<PerClass>,
}

impl Totals {
    pub(crate) fn new(actions: usize) -> Totals {
        Totals {
            regrets: vec![[0.0; CLASSES]; actions],
            strategy: vec![[0.0; CLASSES]; actions],
        }
    }
}

/// 한 전략을 평가하며 노드마다 모으는 결과.
struct Report<'a> {
    strategy: &'a PreflopStrategy,
    decisions: Vec<Option<DecisionValues>>,
    flops: Vec<Option<FlopReach>>,
}

struct Worth {
    /// 두 플레이어가 주어진 전략을 쓸 때.
    average: PerClass,
    /// `hero`만 best response를 쓸 때.
    best: PerClass,
}

impl Side<'_> {
    /// 결정 노드가 아닌 곳의 값.
    fn settle(&self, next: Next, opponent_reach: &PerClass) -> PerClass {
        match next {
            Next::Decision(_) => unreachable!("결정 노드는 순회가 처리한다"),
            Next::Fold { player, loss } => {
                let profit = if player == self.hero { -loss } else { loss };
                weigh(&self.game.pairs, opponent_reach).map(|pairs| pairs * profit)
            }
            Next::Flop(index) => weigh(&self.flops[index], opponent_reach),
            Next::AllInCalled => weigh(&self.game.all_in, opponent_reach),
        }
    }

    /// 한 번 순회하며 `hero`의 누적값을 갱신한다.
    fn update(
        &self,
        node: Next,
        discount: Discount,
        totals: &mut [Totals],
        hero_reach: &PerClass,
        opponent_reach: &PerClass,
    ) -> PerClass {
        let Next::Decision(index) = node else {
            return self.settle(node, opponent_reach);
        };
        let nexts = &self.game.next[index];
        let strategy = proportions(&totals[index].regrets);
        let mut node_values = [0.0; CLASSES];
        if self.game.decisions[index].player != self.hero {
            for (&next, frequencies) in nexts.iter().zip(&strategy) {
                let reach = product(opponent_reach, frequencies);
                let values = self.update(next, discount, totals, hero_reach, &reach);
                add(&mut node_values, &values);
            }
            return node_values;
        }

        let action_values: Vec<PerClass> = nexts
            .iter()
            .zip(&strategy)
            .map(|(&next, frequencies)| {
                let reach = product(hero_reach, frequencies);
                self.update(next, discount, totals, &reach, opponent_reach)
            })
            .collect();
        for (values, frequencies) in action_values.iter().zip(&strategy) {
            add(&mut node_values, &product(values, frequencies));
        }
        let totals = &mut totals[index];
        for (action, values) in action_values.iter().enumerate() {
            for class in 0..CLASSES {
                let regret = &mut totals.regrets[action][class];
                let factor = discount.regret_factor(*regret);
                *regret = *regret * factor + values[class] - node_values[class];
                let sum = &mut totals.strategy[action][class];
                // 앞선 자기 행동으로 여기까지 온 만큼만 평균 전략에 더한다.
                *sum = *sum * discount.strategy + hero_reach[class] * strategy[action][class];
            }
        }
        node_values
    }

    /// 한 번 순회하며 `hero`의 결정들과(SB의 시점이면) 플랍의 결과를 `report`에 채운다.
    fn measure(
        &self,
        node: Next,
        report: &mut Report,
        hero_reach: &PerClass,
        opponent_reach: &PerClass,
    ) -> Worth {
        let game = self.game;
        let Next::Decision(index) = node else {
            if let (Next::Flop(flop), PreflopPlayer::Sb) = (node, self.hero) {
                let pairs = weigh(&game.pairs, opponent_reach);
                report.flops[flop] = Some(FlopReach {
                    reach: sum(&product(&pairs, hero_reach)) / game.pair_total,
                    sb: *hero_reach,
                    bb: *opponent_reach,
                });
            }
            let values = self.settle(node, opponent_reach);
            return Worth {
                average: values,
                best: values,
            };
        };
        let strategy = &report.strategy.frequencies[index];
        let nexts = &game.next[index];
        if game.decisions[index].player != self.hero {
            let mut worth = Worth {
                average: [0.0; CLASSES],
                best: [0.0; CLASSES],
            };
            for (&next, frequencies) in nexts.iter().zip(strategy) {
                let reach = product(opponent_reach, frequencies);
                let child = self.measure(next, report, hero_reach, &reach);
                add(&mut worth.average, &child.average);
                add(&mut worth.best, &child.best);
            }
            return worth;
        }

        let pairs = weigh(&game.pairs, opponent_reach);
        let class_reach = product(&pairs, hero_reach).map(|count| count / game.pair_total);
        let reach = sum(&class_reach);
        let mut worth = Worth {
            average: [0.0; CLASSES],
            best: [f64::NEG_INFINITY; CLASSES],
        };
        let mut average_frequencies = Vec::with_capacity(nexts.len());
        let mut action_evs = Vec::with_capacity(nexts.len());
        for (&next, frequencies) in nexts.iter().zip(strategy) {
            let own_reach = product(hero_reach, frequencies);
            let child = self.measure(next, report, &own_reach, opponent_reach);
            add(&mut worth.average, &product(&child.average, frequencies));
            for (best, value) in worth.best.iter_mut().zip(&child.best) {
                *best = best.max(*value);
            }
            average_frequencies.push(if reach > 0.0 {
                sum(&product(&class_reach, frequencies)) / reach
            } else {
                0.0
            });
            action_evs.push(std::array::from_fn(|class| {
                (pairs[class] > 0.0).then(|| child.average[class] / pairs[class])
            }));
        }
        report.decisions[index] = Some(DecisionValues {
            reach,
            class_reach,
            average_frequencies,
            action_evs,
        });
        worth
    }
}

/// 클래스마다 행동의 양수 값에 비례하는 빈도. 양수가 없으면 균등하게 나눈다.
pub(crate) fn proportions(values: &[PerClass]) -> Vec<PerClass> {
    let mut totals = [0.0; CLASSES];
    for action in values {
        for (total, value) in totals.iter_mut().zip(action) {
            *total += value.max(0.0);
        }
    }
    let even = 1.0 / values.len() as f64;
    values
        .iter()
        .map(|action| {
            std::array::from_fn(|class| {
                if totals[class] > 0.0 {
                    action[class].max(0.0) / totals[class]
                } else {
                    even
                }
            })
        })
        .collect()
}

/// 결정마다 [`smoothed_frequencies`]로 정한 전략.
fn smoothed_reply(values: &PreflopValues, temperature: f64) -> PreflopStrategy {
    let of_decision = |decision| smoothed_frequencies(decision, temperature, SMOOTHED_FLOOR);
    PreflopStrategy {
        frequencies: values.decisions.iter().map(of_decision).collect(),
    }
}

/// 행동마다 `exp(EV / temperature)`에 비례하는 빈도. 가장 드문 행동도 `floor`쯤은 한다.
pub(crate) fn smoothed_frequencies(
    decision: &DecisionValues,
    temperature: f64,
    floor: f64,
) -> Vec<PerClass> {
    let evs = &decision.action_evs;
    let mut frequencies = vec![[0.0; CLASSES]; evs.len()];
    for class in 0..CLASSES {
        let ev = |action: &[Option<f64>; CLASSES]| {
            action[class].expect("모든 행동의 빈도가 0보다 커 모든 결정에 이른다")
        };
        let best = evs.iter().map(ev).fold(f64::NEG_INFINITY, f64::max);
        let weight = |action| ((ev(action) - best) / temperature).exp().max(floor);
        let total: f64 = evs.iter().map(weight).sum();
        for (frequencies, action) in frequencies.iter_mut().zip(evs) {
            frequencies[class] = weight(action) / total;
        }
    }
    frequencies
}

/// 결정마다 거기 이른 핸드들의 빈도가 `a`와 `b`에서 평균 얼마나 다른지 재어, 가장 큰 것.
fn widest_gap(values: &PreflopValues, a: &PreflopStrategy, b: &PreflopStrategy) -> f64 {
    let gap = |((a, b), decision): ((&Vec<PerClass>, &Vec<PerClass>), &DecisionValues)| {
        let moved = a.iter().zip(b).flat_map(|(a, b)| {
            let reach = decision.class_reach.iter();
            a.iter()
                .zip(b)
                .zip(reach)
                .map(|((a, b), r)| r * (a - b).abs())
        });
        moved.sum::<f64>() / decision.reach
    };
    let pairs = a.frequencies.iter().zip(&b.frequencies);
    pairs.zip(&values.decisions).map(gap).fold(0.0, f64::max)
}

/// `from`에서 `to` 쪽으로 `step`(0~1)만큼 옮긴 전략.
fn toward(from: &PreflopStrategy, to: &PreflopStrategy, step: f64) -> PreflopStrategy {
    let mix = |from: &PerClass, to: &PerClass| {
        std::array::from_fn(|class| from[class] + step * (to[class] - from[class]))
    };
    let of_decision = |(from, to): (&Vec<PerClass>, &Vec<PerClass>)| {
        from.iter()
            .zip(to)
            .map(|(from, to)| mix(from, to))
            .collect()
    };
    PreflopStrategy {
        frequencies: from
            .frequencies
            .iter()
            .zip(&to.frequencies)
            .map(of_decision)
            .collect(),
    }
}

/// `matrix`의 행을 상대의 도달 확률로 가중해 더한다.
pub(crate) fn weigh(matrix: &Matrix, opponent_reach: &PerClass) -> PerClass {
    let mut out = [0.0; CLASSES];
    for (row, &reach) in matrix.iter().zip(opponent_reach) {
        // 풀이 중의 전략은 빈도가 0인 클래스가 많아, 건너뛰면 시간이 크게 준다.
        if reach == 0.0 {
            continue;
        }
        for (out, value) in out.iter_mut().zip(row) {
            *out += reach * value;
        }
    }
    out
}

pub(crate) fn product(a: &PerClass, b: &PerClass) -> PerClass {
    std::array::from_fn(|class| a[class] * b[class])
}

pub(crate) fn add(out: &mut PerClass, values: &PerClass) {
    for (out, value) in out.iter_mut().zip(values) {
        *out += value;
    }
}

pub(crate) fn sum(values: &PerClass) -> f64 {
    values.iter().sum()
}
