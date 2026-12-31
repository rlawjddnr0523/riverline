//! 대표 플랍 고르기.
//!
//! 고른 플랍들의 승률 `E_S(a, b) = Σ w·W / Σ w·N`이 전체 승률 `E(a, b)`(올인 승률표)에서 벗어난
//! 정도를 콤보 쌍의 수로 가중한 RMS가 작아지도록, 플랍과 가중치를 함께 찾는다. `W`는 플랍에서의
//! 승 수(무승부는 절반), `N`은 콤보 쌍 × 턴·리버의 수다.
//!
//! # 방법
//!
//! `Σ w·N`은 어느 목록이든 전체 평균 `N̄`에 가깝다. 그러면 플랍마다 잔차 `(W - E·N) / N̄`를 적어
//! 둘 수 있고, 제곱 오차는 잔차끼리의 내적 행렬 `G`로 `wᵀGw`가 된다. `G`를 한 번 만들어 두고
//! 아무 목록에서 시작해 플랍 하나를 빼고 하나를 넣는 교체를 나아지지 않을 때까지 되풀이한다.
//! 가중치는 교체를 볼 때마다 `w ≥ 0`, `Σw = 1`에서 다시 최적화한다. 여러 시작점에서 얻은 목록은
//! 어림하지 않은 승률로 가중치를 다시 맞춘 뒤 RMS가 가장 작은 것을 고른다.
//!
//! # 비율 맞춤
//!
//! 승률의 오차만 줄이면 목록의 수트 구성과 페어의 비율이 크게 치우칠 수 있다. 페어나 모노톤
//! 보드는 플랍 이후의 베팅이 달라, 그 치우침은 승률 오차로는 드러나지 않는다. 그래서
//! [`FlopSearch::balance`]를 켜면 비율에서 벗어난 만큼의 벌점을 더해 모노톤, 투톤, 보드에 페어가
//! 있는 비율을 전체에 맞춘다. 저장된 목록은 켜고 만든 것이다.
//!
//! 결과는 시드에만 달렸고 스레드 수와 무관하다.

use rayon::ThreadPoolBuilder;
use rayon::prelude::*;

use crate::all_in::all_in_matchup;
use crate::flop_equity::{FlopEquities, canonical_flops};
use crate::hand_class::HandClass;
use crate::representative_flops::FlopList;

const CLASSES: usize = HandClass::COUNT;
/// 비율을 맞출 때 벗어난 비율의 제곱에 곱하는 값. 승률의 제곱 오차보다 훨씬 커서, 고른 목록의
/// 비율은 전체와 거의 같아진다.
const BALANCE_PENALTY: f64 = 100.0;
/// 비율을 맞추는 항목: 모노톤, 투톤, 보드에 페어가 있음. 레인보우와 페어 없음은 나머지다.
const FEATURES: usize = 3;
/// 정확한 승률로 가중치를 다시 맞추는 횟수.
const REFINEMENTS: usize = 8;

/// 대표 플랍을 찾는 조건.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FlopSearch {
    /// 고를 플랍의 수.
    pub count: usize,
    pub seed: u64,
    /// 모노톤, 투톤(나머지는 레인보우), 보드에 페어가 있는 비율(트립스 포함)을 전체에 맞춘다.
    /// 트립스의 비율은 따로 맞추지 않는다.
    pub balance: bool,
    /// 시작점의 수.
    pub starts: usize,
    /// 시작점마다, 몇 장을 무작위로 바꿔 다시 찾아보는 횟수.
    pub kicks: usize,
    /// 0이면 코어 수만큼 쓴다.
    pub threads: usize,
}

impl FlopSearch {
    /// 저장된 목록을 만든 조건. 비율을 맞추고 코어를 모두 쓴다. 11스레드에서 두 목록을 합쳐
    /// 2분 안팎이다.
    pub fn saved(list: FlopList) -> FlopSearch {
        let (count, starts, kicks) = match list {
            FlopList::Thirty => (30, 44, 200),
            FlopList::Hundred => (100, 11, 40),
        };
        FlopSearch {
            count,
            seed: 1,
            balance: true,
            starts,
            kicks,
            threads: 0,
        }
    }
}

/// 고른 플랍 하나.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SelectedFlop {
    /// [`FlopEquities::flops`]의 인덱스.
    pub flop: usize,
    pub weight: f64,
}

/// 고른 플랍들의 승률이 전체에서 벗어난 정도.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FlopError {
    /// 콤보 쌍의 수로 가중한 RMS. 에퀴티(0~1) 단위다.
    pub rms: f64,
    /// 가장 크게 벗어난 클래스 쌍의 차이(절댓값).
    pub max: f64,
    /// 그 클래스 쌍.
    pub worst: (HandClass, HandClass),
}

/// 클래스 쌍 `a < b`의 목표. `a == b`는 어느 플랍에서나 정확히 절반이라 오차가 없고, `b > a`는
/// `a > b`와 부호만 다르다.
struct Target {
    cell: usize,
    equity: f64,
    /// 전체 플랍에서 평균한 `N`.
    mean_total: f64,
    /// 제곱 오차에서의 몫. 두 방향을 합친 것이다.
    share: f64,
}

fn all_combo_pairs() -> f64 {
    (1_326 * 1_225) as f64
}

fn targets() -> Vec<Target> {
    let mut targets = Vec::with_capacity(CLASSES * (CLASSES - 1) / 2);
    for a in HandClass::all() {
        for b in HandClass::all().filter(|&b| b > a) {
            let matchup = all_in_matchup(a, b);
            targets.push(Target {
                cell: a.index() * CLASSES + b.index(),
                equity: matchup.equity(),
                // 보드 하나에는 플랍이 10가지 들어 있고, 플랍은 22,100가지다.
                mean_total: matchup.total() as f64 * 10.0 / 22_100.0,
                share: 2.0 * f64::from(matchup.combo_pairs) / all_combo_pairs(),
            });
        }
    }
    targets
}

/// 플랍 하나의 `W - E·N`.
fn residual(equities: &FlopEquities, targets: &[Target], flop: usize) -> Vec<f64> {
    targets
        .iter()
        .map(|target| {
            let matchup = equities.cell(flop, target.cell);
            let won = f64::from(matchup.wins) + 0.5 * f64::from(matchup.ties);
            won - target.equity * matchup.total() as f64
        })
        .collect()
}

/// 플랍의 수트 구성과 페어에서 전체의 비율을 뺀 것.
fn features(equities: &FlopEquities) -> Vec<[f64; FEATURES]> {
    let of = |cards: [crate::card::Card; 3]| {
        let [a, b, c] = cards.map(|card| card.suit());
        let suits = 1 + usize::from(b != a) + usize::from(c != a && c != b);
        let [a, b, c] = cards.map(|card| card.rank());
        let paired = a == b || b == c || a == c;
        [suits == 1, suits == 2, paired].map(|is| f64::from(u8::from(is)))
    };
    let mut whole = [0.0; FEATURES];
    for (cards, count) in canonical_flops() {
        for (sum, value) in whole.iter_mut().zip(of(cards)) {
            *sum += value * f64::from(count) / 22_100.0;
        }
    }
    equities
        .flops()
        .iter()
        .map(|&(cards, _)| {
            let mut values = of(cards);
            for (value, whole) in values.iter_mut().zip(whole) {
                *value -= whole;
            }
            values
        })
        .collect()
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    // 부동소수점 덧셈은 순서를 바꿀 수 없어, 묶어 주지 않으면 벡터 명령을 쓰지 않는다.
    const LANES: usize = 8;
    let mut sums = [0.0; LANES];
    let ((a_chunks, a_tail), (b_chunks, b_tail)) = (a.as_chunks::<LANES>(), b.as_chunks::<LANES>());
    for (a, b) in a_chunks.iter().zip(b_chunks) {
        for lane in 0..LANES {
            sums[lane] += a[lane] * b[lane];
        }
    }
    let tail: f64 = a_tail.iter().zip(b_tail).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f64>() + tail
}

/// 대칭 행렬. 행 우선으로 `size × size`칸이다.
struct Matrix {
    size: usize,
    values: Vec<f64>,
}

impl Matrix {
    /// `rows`끼리의 내적. 거의 같은 플랍이 있어도 풀 수 있도록 대각선을 아주 조금 키운다.
    /// `balance`가 있으면 비율에서 벗어난 만큼을 더한다.
    fn gram(rows: &[Vec<f64>], balance: Option<&[[f64; FEATURES]]>) -> Matrix {
        let size = rows.len();
        let upper: Vec<Vec<f64>> = (0..size)
            .into_par_iter()
            .map(|i| {
                (i..size)
                    .map(|j| {
                        let penalty = balance.map_or(0.0, |f| BALANCE_PENALTY * dot(&f[i], &f[j]));
                        dot(&rows[i], &rows[j]) + penalty
                    })
                    .collect()
            })
            .collect();
        let mut values = vec![0.0; size * size];
        for (i, row) in upper.into_iter().enumerate() {
            for (offset, value) in row.into_iter().enumerate() {
                let j = i + offset;
                values[i * size + j] = value;
                values[j * size + i] = value;
            }
        }
        let trace: f64 = (0..size).map(|i| values[i * size + i]).sum();
        for i in 0..size {
            values[i * size + i] += 1e-10 * trace / size as f64;
        }
        Matrix { size, values }
    }

    fn row(&self, i: usize) -> &[f64] {
        &self.values[i * self.size..][..self.size]
    }

    /// `indices`의 행과 열만 남긴다.
    fn pick(&self, indices: &[usize]) -> Matrix {
        let values = indices
            .iter()
            .flat_map(|&i| indices.iter().map(move |&j| self.row(i)[j]))
            .collect();
        Matrix {
            size: indices.len(),
            values,
        }
    }

    /// 콜레스키 분해한 아래 삼각 행렬.
    fn cholesky(&self) -> Vec<f64> {
        let n = self.size;
        let mut lower = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..=i {
                let sum = self.row(i)[j] - dot(&lower[i * n..][..j], &lower[j * n..][..j]);
                lower[i * n + j] = if i == j {
                    sum.max(f64::MIN_POSITIVE).sqrt()
                } else {
                    sum / lower[j * n + j]
                };
            }
        }
        lower
    }

    /// `w ≥ 0`, `Σw = 1`에서 `wᵀAw`가 가장 작은 `w`와 그 값.
    fn minimize_on_simplex(&self) -> (Vec<f64>, f64) {
        let n = self.size;
        let mut weights = vec![1.0 / n as f64; n];
        // 0으로 묶지 않은 칸.
        let mut free: Vec<usize> = (0..n).collect();
        for _ in 0..10 * n {
            // 묶지 않은 칸에서 합이 1인 최솟값은 `A y = 1`의 해를 합으로 나눈 것이다.
            let lower = self.pick(&free).cholesky();
            let mut solution = solve_lower(&lower, vec![1.0; free.len()]);
            solve_upper(&lower, &mut solution);
            let sum: f64 = solution.iter().sum();
            for value in &mut solution {
                *value /= sum;
            }

            if solution.iter().all(|&value| value > 0.0) {
                weights.fill(0.0);
                for (&i, &value) in free.iter().zip(&solution) {
                    weights[i] = value;
                }
                let gradient: Vec<f64> = (0..n).map(|i| dot(self.row(i), &weights)).collect();
                let value = dot(&gradient, &weights);
                // 0에 묶은 칸 중 늘리면 값이 줄어드는 것을 다시 푼다.
                let release = (0..n)
                    .filter(|i| !free.contains(i))
                    .min_by(|&a, &b| gradient[a].total_cmp(&gradient[b]))
                    .filter(|&i| gradient[i] < value * (1.0 - 1e-9));
                match release {
                    Some(i) => free.push(i),
                    None => break,
                }
            } else {
                // 해 쪽으로 가다가 처음 0이 되는 곳에서 멈추고 그 칸을 묶는다.
                let step = free
                    .iter()
                    .zip(&solution)
                    .filter(|&(_, &to)| to <= 0.0)
                    .map(|(&i, &to)| (weights[i] / (weights[i] - to), i))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .expect("0 이하인 칸이 있다");
                for (&i, &to) in free.iter().zip(&solution) {
                    weights[i] += step.0 * (to - weights[i]);
                }
                weights[step.1] = 0.0;
                free.retain(|&i| weights[i] > 0.0);
            }
        }
        let value = (0..n)
            .map(|i| weights[i] * dot(self.row(i), &weights))
            .sum();
        (weights, value)
    }
}

/// `L x = b`.
fn solve_lower(lower: &[f64], mut b: Vec<f64>) -> Vec<f64> {
    let n = b.len();
    for i in 0..n {
        b[i] = (b[i] - dot(&lower[i * n..][..i], &b[..i])) / lower[i * n + i];
    }
    b
}

/// `Lᵀ x = b`.
fn solve_upper(lower: &[f64], b: &mut [f64]) {
    let n = b.len();
    for i in (0..n).rev() {
        for j in i + 1..n {
            b[i] -= lower[j * n + i] * b[j];
        }
        b[i] /= lower[i * n + i];
    }
}

/// SplitMix64.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 이상 `n` 미만. `n`이 작아 치우침은 무시한다.
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// `chosen`에 없는 수.
    fn outside(&mut self, n: usize, chosen: &[usize]) -> usize {
        loop {
            let value = self.below(n);
            if !chosen.contains(&value) {
                return value;
            }
        }
    }
}

/// 교체를 되풀이해 `chosen`을 더 나아지지 않을 때까지 고치고, 그때의 값을 돌려준다.
fn descend(gram: &Matrix, chosen: &mut [usize]) -> f64 {
    let (candidates, count) = (gram.size, chosen.len());
    let mut best = gram.pick(chosen).minimize_on_simplex().1;
    // 남긴 플랍들에 대한 `L⁻¹ G`. 행은 남긴 플랍, 열은 넣어 볼 후보다.
    let mut solved = vec![0.0; (count - 1) * candidates];
    loop {
        let mut changed = false;
        for at in 0..count {
            let mut kept = chosen.to_vec();
            kept.remove(at);
            let lower = gram.pick(&kept).cholesky();
            let ones = solve_lower(&lower, vec![1.0; kept.len()]);
            let n = kept.len();
            for i in 0..n {
                let (above, rest) = solved.split_at_mut(i * candidates);
                let row = &mut rest[..candidates];
                row.copy_from_slice(gram.row(kept[i]));
                for m in 0..i {
                    let factor = lower[i * n + m];
                    for (value, &other) in row.iter_mut().zip(&above[m * candidates..]) {
                        *value -= factor * other;
                    }
                }
                let diagonal = lower[i * n + i];
                for value in row {
                    *value /= diagonal;
                }
            }
            // 후보를 하나 넣었을 때 `w ≥ 0`을 무시한 최솟값. 실제 값은 이보다 작지 않다.
            let mut schur: Vec<f64> = (0..candidates).map(|j| gram.row(j)[j]).collect();
            let mut gap = vec![1.0; candidates];
            for (row, &one) in solved.chunks_exact(candidates).zip(&ones) {
                for ((schur, gap), &value) in schur.iter_mut().zip(&mut gap).zip(row) {
                    *schur -= value * value;
                    *gap -= value * one;
                }
            }
            let base = dot(&ones, &ones);
            let mut promising: Vec<(f64, usize)> = (0..candidates)
                .filter(|j| schur[*j] > 0.0)
                .map(|j| (1.0 / (base + gap[j] * gap[j] / schur[j]), j))
                .filter(|&(bound, j)| bound < best * (1.0 - 1e-9) && !chosen.contains(&j))
                .collect();
            promising.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

            let mut found = None;
            for (bound, j) in promising {
                if bound >= best * (1.0 - 1e-9) {
                    break;
                }
                let mut next = chosen.to_vec();
                next[at] = j;
                let value = gram.pick(&next).minimize_on_simplex().1;
                if value < best * (1.0 - 1e-9) {
                    best = value;
                    found = Some(j);
                }
            }
            if let Some(j) = found {
                chosen[at] = j;
                changed = true;
            }
        }
        if !changed {
            return best;
        }
    }
}

/// 시작점 하나에서 찾은 플랍들.
fn search_from(gram: &Matrix, search: &FlopSearch, start: usize) -> Vec<usize> {
    let mut random = Random(search.seed);
    // 시작점마다 다른 수열을 쓴다.
    random.0 = random.next().wrapping_add(start as u64);
    random.0 = random.next();

    let mut chosen = Vec::with_capacity(search.count);
    while chosen.len() < search.count {
        chosen.push(random.outside(gram.size, &chosen));
    }
    let mut best = descend(gram, &mut chosen);
    for _ in 0..search.kicks {
        let mut next = chosen.clone();
        for _ in 0..2 + random.below(3) {
            let at = random.below(next.len());
            next[at] = random.outside(gram.size, &next);
        }
        let value = descend(gram, &mut next);
        if value < best * (1.0 - 1e-9) {
            (best, chosen) = (value, next);
        }
    }
    chosen.sort_unstable();
    chosen
}

/// 정확한 승률의 제곱 오차가 작은 가중치. `Σ w·N`을 지금 가중치의 값으로 두고 푸는 것을
/// 되풀이한다.
fn refine_weights(
    equities: &FlopEquities,
    targets: &[Target],
    flops: &[usize],
    features: Option<&[[f64; FEATURES]]>,
) -> Vec<f64> {
    let residuals: Vec<Vec<f64>> = flops
        .iter()
        .map(|&flop| residual(equities, targets, flop))
        .collect();
    let balance: Option<Vec<[f64; FEATURES]>> =
        features.map(|all| flops.iter().map(|&flop| all[flop]).collect());
    let mut totals: Vec<f64> = targets.iter().map(|target| target.mean_total).collect();
    let mut weights = Vec::new();
    for _ in 0..REFINEMENTS {
        let rows: Vec<Vec<f64>> = residuals
            .iter()
            .map(|residual| {
                residual
                    .iter()
                    .zip(targets)
                    .zip(&totals)
                    .map(|((r, target), total)| r * target.share.sqrt() / total)
                    .collect()
            })
            .collect();
        weights = Matrix::gram(&rows, balance.as_deref())
            .minimize_on_simplex()
            .0;
        for (total, target) in totals.iter_mut().zip(targets) {
            let sum: f64 = flops
                .iter()
                .zip(&weights)
                .map(|(&flop, w)| w * equities.cell(flop, target.cell).total() as f64)
                .sum();
            // 모든 플랍에서 막힌 클래스 쌍은 0으로 나누지 않는다.
            if sum > 0.0 {
                *total = sum;
            }
        }
    }
    weights
}

/// 정해진 플랍들(`equities.flops()`의 인덱스)의 가중치를 최적화한다. 순서는 `flops`와 같고, 쓸
/// 필요가 없는 플랍의 가중치는 0일 수 있다.
pub fn optimize_flop_weights(equities: &FlopEquities, flops: &[usize], balance: bool) -> Vec<f64> {
    let features = balance.then(|| features(equities));
    refine_weights(equities, &targets(), flops, features.as_deref())
}

/// 고른 플랍들의 승률을 전체 승률과 비교한다.
pub fn flop_error(equities: &FlopEquities, selected: &[SelectedFlop]) -> FlopError {
    let first = HandClass::all().next().expect("169종이다");
    let mut error = FlopError {
        rms: 0.0,
        max: 0.0,
        worst: (first, first),
    };
    for a in HandClass::all() {
        for b in HandClass::all() {
            let whole = all_in_matchup(a, b);
            let (mut won, mut total) = (0.0, 0.0);
            for flop in selected {
                let matchup = equities.matchup(flop.flop, a, b);
                won += flop.weight * (f64::from(matchup.wins) + 0.5 * f64::from(matchup.ties));
                total += flop.weight * matchup.total() as f64;
            }
            // 고른 플랍 모두에서 콤보 쌍이 없는 클래스 쌍은 값을 구할 수 없어 가장 크게 벗어난
            // 것으로 친다.
            let difference = if total > 0.0 {
                (won / total - whole.equity()).abs()
            } else {
                1.0
            };
            error.rms += f64::from(whole.combo_pairs) * difference * difference;
            if difference > error.max {
                (error.max, error.worst) = (difference, (a, b));
            }
        }
    }
    error.rms = (error.rms / all_combo_pairs()).sqrt();
    error
}

/// `equities`의 플랍 중에서 `search.count`개와 가중치를 고른다. 결과는 플랍 인덱스 순이다.
///
/// # Panics
///
/// `count`가 2보다 작거나 후보보다 많을 때, `starts`가 0일 때.
pub fn select_flops(equities: &FlopEquities, search: &FlopSearch) -> Vec<SelectedFlop> {
    let candidates = equities.flops().len();
    assert!((2..=candidates).contains(&search.count) && search.starts > 0);
    let pool = ThreadPoolBuilder::new()
        .num_threads(search.threads)
        .build()
        .expect("스레드 풀을 만들 수 있다");
    pool.install(|| {
        let targets = targets();
        let features = search.balance.then(|| features(equities));
        let rows: Vec<Vec<f64>> = (0..candidates)
            .into_par_iter()
            .map(|flop| {
                let mut row = residual(equities, &targets, flop);
                for (value, target) in row.iter_mut().zip(&targets) {
                    *value *= target.share.sqrt() / target.mean_total;
                }
                row
            })
            .collect();
        let gram = Matrix::gram(&rows, features.as_deref());
        drop(rows);

        let found: Vec<(f64, Vec<SelectedFlop>)> = (0..search.starts)
            .into_par_iter()
            .map(|start| {
                let flops = search_from(&gram, search, start);
                let weights = refine_weights(equities, &targets, &flops, features.as_deref());
                let selected: Vec<SelectedFlop> = flops
                    .into_iter()
                    .zip(weights)
                    .map(|(flop, weight)| SelectedFlop { flop, weight })
                    .collect();
                // 가중치가 0인 플랍이 있으면 정한 수를 못 채운 것이라 뒤로 미룬다.
                let score = if selected.iter().all(|s| s.weight > 0.0) {
                    flop_error(equities, &selected).rms
                } else {
                    f64::INFINITY
                };
                (score, selected)
            })
            .collect();
        found
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("시작점이 하나 이상이다")
            .1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplex_minimum_drops_a_flop_that_only_hurts() {
        // 세 번째 칸은 앞의 두 칸과 같은 쪽으로 더 멀리 있어 쓰지 않는 것이 낫다.
        let rows = vec![vec![1.0, 1.0], vec![-1.0, 1.0], vec![0.0, 3.0]];
        let (weights, value) = Matrix::gram(&rows, None).minimize_on_simplex();
        assert!((weights[0] - 0.5).abs() < 1e-6, "{weights:?}");
        assert!((weights[1] - 0.5).abs() < 1e-6, "{weights:?}");
        assert_eq!(weights[2], 0.0);
        assert!((value - 1.0).abs() < 1e-6, "{value}");
    }

    #[test]
    fn descending_finds_the_pair_that_cancels_out() {
        let rows = vec![
            vec![5.0, 1.0],
            vec![4.0, -2.0],
            vec![1.0, 2.0],
            vec![3.0, 3.0],
            vec![-1.0, -2.0],
        ];
        let mut chosen = vec![0, 1];
        let value = descend(&Matrix::gram(&rows, None), &mut chosen);
        chosen.sort_unstable();
        assert_eq!(chosen, [2, 4]);
        assert!(value < 1e-6, "{value}");
    }
}
