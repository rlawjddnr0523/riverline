//! 스팟 하나를 뒤에서 풀면서, 푸는 동안에도 전략을 보여 주는 작업대.
//!
//! 화면이 무엇인지와 상관없다. 지금은 브라우저가 쓰고, 나중에 데스크톱 앱이 그대로 쓸 수 있다.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gto_solver::{
    NodeDetails, PathError, Progress, Solution, SpotConfig, SpotError, estimate, solve_until,
};
use serde::Serialize;

/// 풀이의 최대 반복 횟수. 목표에 닿지 못하는 스팟이 끝없이 도는 것만 막는다.
const MAX_ITERATIONS: u32 = 20_000;

/// 한 번에 스팟 하나를 맡는다. 새 스팟을 시작하면 앞의 답은 버린다.
#[derive(Default)]
pub struct Workbench {
    job: Mutex<Option<Arc<Job>>>,
}

/// 목표에 닿을 때마다 답을 넘겨받는 일. 보통 저장이다.
pub type Finished = Box<dyn Fn(&Solution) + Send + Sync>;

/// 맡은 스팟과 그 풀이.
struct Job {
    spot: SpotConfig,
    finished: Finished,
    /// 한 번도 멈추지 않았으면 `None`이다.
    solution: Mutex<Option<Solution>>,
    /// 전략을 보려고 `solution`을 기다리는 요청의 수. 있으면 풀이가 잠깐 비켜 준다.
    viewers: AtomicUsize,
    /// 멈추라는 요청.
    stop: AtomicBool,
    status: Mutex<Status>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Solving,
    /// 도중에 멈췄다. 이어서 풀 수 있다.
    Stopped,
    /// 목표에 닿았다.
    Finished,
    /// 풀지 못하고 끝났다. 이어서 풀 수 없다.
    Failed,
}

/// 풀이가 어디까지 왔는지.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Status {
    pub state: State,
    pub iterations: u32,
    /// 마지막으로 잰 exploitability. 아직 재지 않았으면 `None`이다.
    pub exploitability: Option<f64>,
    /// 처음 잰 exploitability. 진행 막대의 시작점이다.
    pub first_exploitability: Option<f64>,
    pub target: f64,
    /// 멈춰 있던 시간을 뺀 풀이 시간.
    pub seconds: f64,
    #[serde(skip)]
    resumed_at: Option<Instant>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum WorkError {
    Spot(SpotError),
    /// 예상 메모리가 한도를 넘는다.
    TooLarge {
        needed: u64,
        limit: u64,
    },
    /// 이미 푸는 중이다.
    Busy,
    /// 맡은 스팟이 없다.
    Nothing,
    /// 풀이가 실패해서 보여 줄 전략이 없다.
    NotReady,
    Path(PathError),
}

impl std::fmt::Display for WorkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let gigabytes = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        match self {
            WorkError::Spot(error) => error.fmt(f),
            WorkError::TooLarge { needed, limit } => write!(
                f,
                "메모리가 {:.1}GB 필요한데 한도는 {:.1}GB입니다. 벳 크기를 줄이거나 레인지를 좁혀 주세요",
                gigabytes(*needed),
                gigabytes(*limit)
            ),
            WorkError::Busy => f.write_str("이미 풀고 있습니다. 먼저 멈춰 주세요"),
            WorkError::Nothing => f.write_str("푼 스팟이 없습니다"),
            WorkError::NotReady => f.write_str("보여 줄 전략이 없습니다"),
            WorkError::Path(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for WorkError {}

/// 다른 요청이 패닉했어도 담긴 값은 쓸 수 있다.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Workbench {
    /// `spot`을 뒤에서 풀기 시작한다. 예상 메모리가 `memory_limit`바이트를 넘으면 시작하지 않는다.
    /// 목표에 닿으면 `finished`를 부르고 나서 다 풀었다고 알린다.
    pub fn start(
        &self,
        mut spot: SpotConfig,
        memory_limit: u64,
        finished: Finished,
    ) -> Result<(), WorkError> {
        let needed = estimate(&spot).map_err(WorkError::Spot)?.memory_bytes;
        if needed > memory_limit {
            return Err(WorkError::TooLarge {
                needed,
                limit: memory_limit,
            });
        }
        spot.max_iterations = MAX_ITERATIONS;
        let mut current = lock(&self.job);
        if current.as_ref().is_some_and(|job| job.is_solving()) {
            return Err(WorkError::Busy);
        }
        // 앞의 답을 먼저 버려야 메모리를 두 배로 쓰지 않는다.
        *current = None;
        let target = spot.target_exploitability;
        let job = Arc::new(Job {
            spot,
            finished,
            solution: Mutex::new(None),
            viewers: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            status: Mutex::new(Status {
                state: State::Solving,
                iterations: 0,
                exploitability: None,
                first_exploitability: None,
                target,
                seconds: 0.0,
                resumed_at: None,
            }),
        });
        *current = Some(Arc::clone(&job));
        job.run();
        Ok(())
    }

    /// 맡은 스팟과 답을 버린다. 푸는 중이면 거절한다.
    pub fn clear(&self) -> Result<(), WorkError> {
        let mut current = lock(&self.job);
        if current.as_ref().is_some_and(|job| job.is_solving()) {
            return Err(WorkError::Busy);
        }
        *current = None;
        Ok(())
    }

    /// 멈추라고 알린다. 하던 반복을 마치고 멈춘다.
    pub fn stop(&self) -> Result<(), WorkError> {
        self.current()?.stop.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// 멈춘 풀이나 다 푼 풀이를 `target`까지 이어서 푼다.
    pub fn resume(&self, target: f64) -> Result<(), WorkError> {
        // 스팟의 목표와 같은 규칙이다.
        if !(target > 0.0 && target.is_finite()) {
            return Err(WorkError::Spot(SpotError::InvalidTargetExploitability(
                target,
            )));
        }
        let job = self.current()?;
        {
            let mut status = lock(&job.status);
            match status.state {
                State::Solving => return Err(WorkError::Busy),
                State::Failed => return Err(WorkError::Nothing),
                State::Stopped | State::Finished => {}
            }
            status.state = State::Solving;
            status.target = target;
        }
        job.stop.store(false, Ordering::Relaxed);
        job.run();
        Ok(())
    }

    pub fn status(&self) -> Option<Status> {
        let job = self.current().ok()?;
        let mut status = lock(&job.status).clone();
        if let Some(resumed_at) = status.resumed_at {
            status.seconds += resumed_at.elapsed().as_secs_f64();
        }
        Some(status)
    }

    /// 목표에 닿아 멈춰 있는지.
    pub fn is_finished(&self) -> bool {
        self.status()
            .is_some_and(|status| status.state == State::Finished)
    }

    /// 맡은 스팟의 설정.
    pub fn spot(&self) -> Result<SpotConfig, WorkError> {
        Ok(self.current()?.spot.clone())
    }

    /// 지금까지의 답에서 `path`의 전략과 그 답의 exploitability. 푸는 중이면 하던 반복이 끝나기를 기다렸다가 보여 주고, 풀이는
    /// 그 뒤에 이어진다.
    pub fn node(&self, path: &str) -> Result<(NodeDetails, f64), WorkError> {
        let job = self.current()?;
        loop {
            job.viewers.fetch_add(1, Ordering::Relaxed);
            let solution = lock(&job.solution);
            job.viewers.fetch_sub(1, Ordering::Relaxed);
            if let Some(solution) = solution.as_ref() {
                let details = solution.details_at(path).map_err(WorkError::Path)?;
                return Ok((details, solution.exploitability()));
            }
            drop(solution);
            // 방금 시작해서 첫 반복이 아직 끝나지 않았다.
            if !job.is_solving() {
                return Err(WorkError::NotReady);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn current(&self) -> Result<Arc<Job>, WorkError> {
        lock(&self.job).clone().ok_or(WorkError::Nothing)
    }
}

/// 창을 닫으면 풀이도 멈춘다.
impl Drop for Workbench {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl Job {
    fn is_solving(&self) -> bool {
        lock(&self.status).state == State::Solving
    }

    fn run(self: Arc<Self>) {
        lock(&self.status).resumed_at = Some(Instant::now());
        std::thread::spawn(move || {
            let job = Arc::clone(&self);
            // 풀이가 패닉해도 화면이 "푸는 중"에 멈춰 있지 않게 한다.
            let state = std::thread::spawn(move || job.solve()).join();
            let mut status = lock(&self.status);
            status.state = state.unwrap_or(State::Failed);
            if let Some(resumed_at) = status.resumed_at.take() {
                status.seconds += resumed_at.elapsed().as_secs_f64();
            }
        });
    }

    fn solve(&self) -> State {
        let target = lock(&self.status).target;
        loop {
            // 잠금은 먼저 기다린 쪽에 주지 않으므로, 보려는 요청이 다 가져갈 때까지 비켜 준다.
            while self.viewers.load(Ordering::Relaxed) > 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut solution = lock(&self.solution);
            let observe = |event: Progress<'_>| self.observe(event);
            match solution.as_mut() {
                Some(solution) => solution.resume(target, MAX_ITERATIONS, observe),
                None => match solve_until(&self.spot, observe) {
                    Ok(solved) => *solution = Some(solved),
                    Err(_) => return State::Failed,
                },
            }
            let solution = solution.as_ref().expect("바로 위에서 풀었다");
            if solution.exploitability() <= target || solution.iterations() >= MAX_ITERATIONS {
                (self.finished)(solution);
                return State::Finished;
            }
            if self.stop.load(Ordering::Relaxed) {
                return State::Stopped;
            }
        }
    }

    fn observe(&self, event: Progress<'_>) -> ControlFlow<()> {
        let mut status = lock(&self.status);
        match event {
            Progress::Iterated { iterations } => status.iterations = iterations,
            Progress::Checked { exploitability, .. } => {
                status.exploitability = Some(exploitability);
                status.first_exploitability.get_or_insert(exploitability);
            }
        }
        if self.stop.load(Ordering::Relaxed) || self.viewers.load(Ordering::Relaxed) > 0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gto_solver::{parse_cards, solve};

    const LIMIT: u64 = 1 << 30;

    fn spot(board: &str, target: f64) -> SpotConfig {
        SpotConfig {
            board: parse_cards(board).unwrap(),
            oop_range: "22+,A2s+,K9s+,QJs,ATo+".parse().unwrap(),
            ip_range: "55+,A8s+,KTs+,JTs,AJo+".parse().unwrap(),
            starting_pot: 10.0,
            effective_stack: 40.0,
            target_exploitability: target,
            threads: 2,
            ..SpotConfig::default()
        }
    }

    fn ignore() -> Finished {
        Box::new(|_| {})
    }

    fn wait(bench: &Workbench, done: impl Fn(&Status) -> bool) -> Status {
        let started = Instant::now();
        loop {
            let status = bench.status().unwrap();
            if done(&status) {
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "{status:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_finished_job_shows_the_same_strategy_as_solving_at_once() {
        let bench = Workbench::default();
        let spot = spot("Ks7d2c5h9s", 0.001);
        let finished = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&finished);
        let count: Finished = Box::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
        });
        bench.start(spot.clone(), LIMIT, count).unwrap();
        let status = wait(&bench, |status| status.state != State::Solving);
        assert_eq!(status.state, State::Finished);
        assert_eq!(finished.load(Ordering::Relaxed), 1);
        assert!(status.exploitability.unwrap() <= 0.001);

        let expected = solve(&SpotConfig {
            max_iterations: MAX_ITERATIONS,
            ..spot
        })
        .unwrap();
        assert_eq!(status.iterations, expected.iterations());
        let (node, exploitability) = bench.node("check").unwrap();
        assert_eq!(node, expected.details_at("check").unwrap());
        assert_eq!(exploitability, expected.exploitability());
    }

    /// 전략을 보거나 멈췄다 이어서 풀어도 목표에 닿고, 보는 동안 풀이가 앞으로 나아간다.
    #[test]
    fn a_job_can_be_viewed_stopped_and_resumed() {
        let bench = Workbench::default();
        bench
            .start(spot("Ks7d2c5h", 1e-9), LIMIT, ignore())
            .unwrap();
        let mut last = 0;
        for _ in 0..5 {
            let (_, exploitability) = bench.node("").unwrap();
            assert!(exploitability.is_finite());
            let status = wait(&bench, |status| status.iterations > last);
            last = status.iterations;
        }
        assert_eq!(
            bench.start(spot("Ks7d2c5h", 0.01), LIMIT, ignore()),
            Err(WorkError::Busy)
        );
        assert_eq!(bench.clear(), Err(WorkError::Busy));

        bench.stop().unwrap();
        let stopped = wait(&bench, |status| status.state != State::Solving);
        assert_eq!(stopped.state, State::Stopped);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(bench.status().unwrap(), stopped);

        let target = stopped.exploitability.unwrap() / 2.0;
        bench.resume(target).unwrap();
        let finished = wait(&bench, |status| status.state != State::Solving);
        assert_eq!(finished.state, State::Finished);
        assert!(finished.exploitability.unwrap() <= target);
        assert!(finished.iterations > stopped.iterations);
        assert!(finished.seconds > stopped.seconds);
    }

    #[test]
    fn problems_are_told_before_solving() {
        let bench = Workbench::default();
        assert_eq!(bench.node(""), Err(WorkError::Nothing));
        assert_eq!(bench.status(), None);
        assert_eq!(bench.resume(0.001), Err(WorkError::Nothing));
        assert!(matches!(
            bench.start(spot("Ks7d2c", 0.01), 1 << 20, ignore()),
            Err(WorkError::TooLarge { .. })
        ));
        assert!(matches!(
            bench.start(spot("Ks7d", 0.01), LIMIT, ignore()),
            Err(WorkError::Spot(SpotError::BoardSize(2)))
        ));
        assert_eq!(bench.status(), None);

        bench
            .start(spot("Ks7d2c5h9s", 0.01), LIMIT, ignore())
            .unwrap();
        wait(&bench, |status| status.state == State::Finished);
        assert!(matches!(bench.node("bet33"), Err(WorkError::Path(_))));
        assert!(matches!(bench.resume(f64::NAN), Err(WorkError::Spot(_))));
        // 다 풀었으면 버리거나 새 스팟을 시작할 수 있다.
        bench.clear().unwrap();
        assert_eq!(bench.status(), None);
        bench
            .start(spot("Ks7d2c5h9d", 0.01), LIMIT, ignore())
            .unwrap();
        wait(&bench, |status| status.state == State::Finished);
    }
}
