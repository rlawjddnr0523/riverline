//! EV가 거의 같은 행동을 섞는 전략으로 푸는 여러 명의 게임.

use std::array;
use std::time::Instant;

use crate::iteration::decisions_ev_change;
use crate::preflop::{
    DecisionValues, PerClass, PreflopError, PreflopStrategy, smoothed_frequencies,
};

use super::{CLASSES, TableGame, TableSolution};

/// 전략과 거기에 맞춘 답의 갈림이 자리 하나마다 이만큼이면 멈춘다. 갈림은 결정마다 빈도가 바뀔 몫을, 핸드
/// 하나에서 그 결정에 이를 확률로 가중해 모두 더한 것이다. 바뀔 행동끼리는 EV가 다듬는 정도쯤만 다르므로,
/// 0.015bb로 다듬을 때 손익이 틀리는 양은 0.0001bb가 되지 않는다.
const TOLERANCE_PER_SEAT: f64 = 1e-3;
/// 갈림이 충분히 줄어도, [`EV_STEPS`]걸음을 더 걷는 동안 행동마다의 EV가 결정마다 평균 이만큼(bb) 넘게
/// 바뀌면 멈추지 않는다. 만 번에 한 번도 하지 않는 행동은 갈림에 거의 들지 않으므로, 갈림만 보면 그 EV가
/// 천천히 움직이는 도중에 멈춘다. 그러면 되풀이의 바퀴마다 이어서 움직여, 플랍과 상관없이 EV가 바뀐다.
const EV_TOLERANCE: f64 = 2e-3;
const EV_STEPS: u32 = 40;
const MAX_STEPS: u32 = 2_000;
/// 두 명일 때보다 작다. 여럿이 한꺼번에 크게 움직이면 서로를 쫓아 돌며 모이지 않는다.
const FIRST_STEP: f64 = 0.05;
/// 폭이 `s`이면 이 값을 `s`로 나눈 만큼 걷는 동안 갈림이 [`PROGRESS`]배 아래로 줄지 않을 때, 서로를 쫓아
/// 도는 것으로 보고 폭을 반으로 줄인다. 갈림은 한 걸음에 많아야 `1 - s`배로 주는데 드문 결정은 그보다 늦다.
/// 서두르면 자리를 잡기 전에 폭이 0에 가까워져 멈춘다.
const PATIENCE: f64 = 1.5;
const PROGRESS: f64 = 0.9;
/// 다듬은 전략에서 가장 드문 행동의 빈도. 모든 결정에 이르게 해 EV를 언제나 알 수 있다. 셋이 남는 곳은
/// 32비트로 더하므로, 드문 행동이 몇 번 겹쳐도 0으로 뭉개지지 않게 두 명일 때보다 크게 둔다.
const FLOOR: f64 = 1e-6;
/// 상대들이 모두 올 확률이 이보다 작은 곳은 [`DEEP_EVERY`]번에 한 번만 본다. 그 밖에는 낸 칩을 모두 잃는
/// 것으로 본다. 아직 많이 갈리는 동안에는 갈림에 비례해 [`COARSEST_RARE`]까지 키워, 처음의 엉뚱한 전략이
/// 온갖 곳에 이르는 동안 시간을 덜 쓴다.
const RARE: f64 = 1e-5;
const COARSEST_RARE: f64 = 1e-3;
const RARE_PER_GAP: f64 = 1e-4;
/// 드문 곳까지 볼 때의 기준은 그때의 기준에 이것을 곱한 것이다. 마지막에는 1e-9라, 가장 드문 행동이 한 번
/// 있는 곳은 모두 본다.
const DEEP: f64 = 1e-4;
/// 드물게 보면 안 된다. 그 사이 상대들의 답이 묵어, 드문 행동이 실제보다 좋아 보이다가 한꺼번에 뒤집힌다.
/// 20번에 한 번일 때는 다 모인 뒤에도 갈림이 수십 배로 튀었다.
const DEEP_EVERY: u32 = 5;

/// 풀이를 시작하는 전략.
#[derive(Clone, PartialEq, Debug)]
pub enum TableStart {
    /// 거의 언제나 폴드한다. 폴드할 수 없으면 체크한다. 드문 곳이 많아 자리가 많을 때 가장 빠르다.
    Fold,
    /// 모든 행동을 똑같이 섞는다.
    Even,
    /// 거의 언제나 올인하거나 콜한다.
    AllIn,
    Strategy(PreflopStrategy),
}

impl TableStart {
    fn strategy(&self, game: &TableGame) -> Result<PreflopStrategy, PreflopError> {
        /// 고르지 않은 행동의 빈도.
        const OTHER: f64 = 1e-3;
        let mostly = |chosen: fn(usize) -> usize| {
            let frequencies = game.decisions.iter().map(|decision| {
                let count = decision.actions.len();
                let share = |action| {
                    if action == chosen(count) {
                        1.0 - OTHER * (count - 1) as f64
                    } else {
                        OTHER
                    }
                };
                (0..count).map(|action| [share(action); CLASSES]).collect()
            });
            PreflopStrategy {
                frequencies: frequencies.collect(),
            }
        };
        Ok(match self {
            TableStart::Fold => mostly(|_| 0),
            TableStart::AllIn => mostly(|count| count - 1),
            TableStart::Even => PreflopStrategy {
                frequencies: game
                    .decisions
                    .iter()
                    .map(|d| vec![[1.0 / d.actions.len() as f64; CLASSES]; d.actions.len()])
                    .collect(),
            },
            TableStart::Strategy(strategy) => {
                game.check_shape(strategy)?;
                strategy.clone()
            }
        })
    }
}

/// 결정마다 맞춘 빈도. 이번에 보지 않은 결정은 `None`이다.
type Reply = Vec<Option<Vec<PerClass>>>;

impl TableGame {
    /// EV가 거의 같은 행동을 섞는 전략으로 푼다. 두 명의 [`PreflopGame::solve_smoothed`]를 넓힌 것이고,
    /// 뜻과 `temperature`는 거기에 있다.
    ///
    /// 셋부터는 답이 하나라는 보장이 없어 `start`에 따라 다른 답에 이를 수도 있다. 다듬은 만큼 균형보다 더
    /// 공략당한다. 얼마나인지는 결과의 [`deviation_gains`](super::TableValues::deviation_gains)에 나온다.
    ///
    /// [`PreflopGame::solve_smoothed`]: crate::PreflopGame::solve_smoothed
    pub fn solve_smoothed(
        &self,
        start: &TableStart,
        temperature: f64,
    ) -> Result<TableSolution, PreflopError> {
        let started = Instant::now();
        if !(temperature.is_finite() && temperature > 0.0) {
            return Err(PreflopError::InvalidTemperature(temperature));
        }
        let mut strategy = start.strategy(self)?;
        let answer = |strategy: &PreflopStrategy, rare| {
            let (_, values) = self.judge_all(strategy, rare);
            let of_decision = |values: &Option<DecisionValues>| {
                let values = values.as_ref()?;
                Some(smoothed_frequencies(values, temperature, FLOOR))
            };
            let reply: Reply = values.iter().map(of_decision).collect();
            (values, reply)
        };
        let tolerance = TOLERANCE_PER_SEAT * self.seats.len() as f64;
        let mut step = FIRST_STEP;
        // 폭을 줄일지 볼 때 견줄 갈림과, 그것을 잰 걸음.
        let (mut least, mut since) = (f64::INFINITY, 0);
        let mut apart = f64::INFINITY;
        // 결정마다, 마지막으로 옮긴 뒤 지난 걸음. 드물어서 보지 않은 걸음은 다음에 볼 때 한꺼번에 옮긴다.
        let mut behind = vec![0i32; self.decisions.len()];
        // EV를 견줄 때 쓰는 앞선 값과 그것을 잰 걸음. 갈림이 충분히 줄었을 때부터 잰다.
        let mut before: Option<(u32, Vec<Option<DecisionValues>>)> = None;
        for iterations in 1..=MAX_STEPS {
            let deep = iterations % DEEP_EVERY == 0;
            let rare = (RARE_PER_GAP * apart).clamp(RARE, COARSEST_RARE);
            let rare = if deep { DEEP * rare } else { rare };
            let (values, reply) = answer(&strategy, rare);
            apart = gap(&values, &strategy, &reply);
            if deep && apart > tolerance {
                before = None;
            } else if deep {
                match &before {
                    Some((at, _)) if iterations - at < EV_STEPS => {}
                    Some((_, before)) if ev_change(before, &values) <= EV_TOLERANCE => {
                        return Ok(TableSolution {
                            values: self.measure(&strategy),
                            strategy,
                            iterations,
                            solve_time: started.elapsed(),
                        });
                    }
                    _ => before = Some((iterations, values)),
                }
            }
            if apart < PROGRESS * least {
                (least, since) = (apart, iterations);
            } else if f64::from(iterations - since) >= PATIENCE / step {
                step /= 2.0;
                (least, since) = (apart, iterations);
            }
            behind.iter_mut().for_each(|behind| *behind += 1);
            let toward = |reply: &Reply| {
                let decisions = strategy.frequencies.iter().zip(reply).zip(&behind);
                let moved = decisions.map(|((from, to), &behind)| match to {
                    Some(to) => nudge(from, to, 1.0 - (1.0 - step).powi(behind)),
                    None => from.clone(),
                });
                PreflopStrategy {
                    frequencies: moved.collect(),
                }
            };
            // 조금 앞을 내다본 곳에서 구한 답으로 옮긴다(extragradient).
            let (_, reply) = answer(&toward(&reply), rare);
            strategy = toward(&reply);
            for (behind, reply) in behind.iter_mut().zip(&reply) {
                if reply.is_some() {
                    *behind = 0;
                }
            }
        }
        Err(PreflopError::SmoothingDidNotSettle)
    }
}

/// 둘 다에서 본 결정들로 구한 [`decisions_ev_change`].
fn ev_change(before: &[Option<DecisionValues>], after: &[Option<DecisionValues>]) -> f64 {
    let both = before.iter().zip(after);
    decisions_ev_change(both.filter_map(|(before, after)| before.as_ref().zip(after.as_ref())))
}

/// 결정마다 `strategy`에서 `reply`로 바뀌는 몫을, 그 결정에 이를 확률로 가중해 더한 것.
fn gap(values: &[Option<DecisionValues>], strategy: &PreflopStrategy, reply: &Reply) -> f64 {
    let decisions = strategy.frequencies.iter().zip(reply).zip(values);
    let seen = decisions.filter_map(|((a, b), values)| Some((a, b.as_ref()?, values.as_ref()?)));
    seen.flat_map(|(a, b, values)| {
        a.iter().zip(b).flat_map(|(a, b)| {
            let classes = a.iter().zip(b).zip(&values.class_reach);
            classes.map(|((a, b), reach)| reach * (a - b).abs())
        })
    })
    .sum()
}

/// 결정 하나의 빈도를 `from`에서 `to` 쪽으로 `step`(0~1)만큼 옮긴 것. 빈도의 로그를 섞는다.
///
/// 빈도를 그대로 섞으면 거의 하지 않던 행동이 한 걸음에 수천 배로 늘고, 상대들이 거기에 맞추기 전에 너무 많이
/// 하게 되어 값이 크게 튄다.
fn nudge(from: &[PerClass], to: &[PerClass], step: f64) -> Vec<PerClass> {
    let mix = |(from, to): (&PerClass, &PerClass)| -> PerClass {
        array::from_fn(|class| (from[class].ln() * (1.0 - step) + to[class].ln() * step).exp())
    };
    let mut mixed: Vec<PerClass> = from.iter().zip(to).map(mix).collect();
    for class in 0..CLASSES {
        let total: f64 = mixed.iter().map(|action| action[class]).sum();
        mixed.iter_mut().for_each(|action| action[class] /= total);
    }
    mixed
}
