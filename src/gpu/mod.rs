//! 리버만 그래픽카드에서 계산하는 풀이의 시험판(이슈 #31).
//!
//! 플랍과 턴은 CPU가 지금 엔진의 코드로 계산한다. 반복 하나에서 플레이어마다 다음을 한 번씩 한다.
//!
//! 1. CPU가 플랍과 턴을 내려가며 리버로 가는 자리마다 두 플레이어의 도달 확률을 구한다.
//! 2. 그래픽카드가 모든 리버를 한꺼번에 계산하고 자리마다의 가치를 돌려준다([`river`]).
//! 3. CPU가 턴과 플랍을 올라오며 누적값을 갱신한다.
//!
//! 순서와 할인이 CPU 풀이와 같아서 반올림이 아니면 같은 답이 나온다. CPU는 계산하는 동안의 값을
//! `f64`로, 그래픽카드는 `f32`로 다룬다.

mod opencl;
mod river;
mod source;

use std::fmt;
use std::time::{Duration, Instant};

use rayon::ThreadPool;
use rayon::prelude::*;

pub use opencl::ClError;
pub use river::{SetupTimes, Tuning};

use crate::board::{Board, Rows};
use crate::dcfr::{self, Discount, Pass};
use crate::exploitability::{self, Play};
use crate::memory;
use crate::routes::End;
use crate::solution::{CHECK_INTERVAL, Progress, Solution, first_choice, thread_pool};
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::tables::{self, Update, View};
use crate::tree::{BetTree, Street};
use crate::values::{add_deals, dot, reach_after_deal, scratch, zeros};
use river::Rivers;

/// 그래픽카드로 풀지 못한 이유.
#[derive(Clone, PartialEq, Debug)]
pub enum GpuError {
    Spot(SpotError),
    /// 플랍부터 푸는 스팟만 다룬다.
    NotFlop,
    /// 누적값이 그래픽카드 메모리에 들어가지 않는다.
    OutOfMemory {
        needed: u64,
        available: u64,
    },
    Device(ClError),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::Spot(error) => error.fmt(f),
            GpuError::NotFlop => f.write_str("그래픽카드 풀이는 플랍 스팟만 다룹니다"),
            GpuError::OutOfMemory { needed, available } => write!(
                f,
                "그래픽카드 메모리가 부족합니다: {:.2}GiB가 필요한데 {:.2}GiB입니다",
                *needed as f64 / (1u64 << 30) as f64,
                *available as f64 / (1u64 << 30) as f64
            ),
            GpuError::Device(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for GpuError {}

impl From<ClError> for GpuError {
    fn from(error: ClError) -> GpuError {
        GpuError::Device(error)
    }
}

impl From<SpotError> for GpuError {
    fn from(error: SpotError) -> GpuError {
        GpuError::Spot(error)
    }
}

/// 그래픽카드 풀이에서 시간과 메모리를 어디에 썼는지. 시간은 초다.
#[derive(Clone, Debug)]
pub struct GpuReport {
    pub device: String,
    pub driver: String,
    pub setup: SetupTimes,
    /// 도달 확률을 올리고, 계산하고, 가치를 받을 때까지. 누적값을 갱신하는 반복만 센다.
    pub river: f64,
    /// 같은 반복에서 CPU가 플랍과 턴을 계산한 시간.
    pub upper: f64,
    /// exploitability를 구한 시간.
    pub checks: f64,
    /// 답을 되가져온 시간.
    pub download: f64,
    /// 그래픽카드가 실제로 계산한 시간. [`Tuning::timed`]일 때만 잰다.
    pub busy: f64,
    /// 그래픽카드 메모리에 잡은 바이트 수.
    pub gpu_bytes: u64,
    /// [`Tuning::verify`]일 때, 다 푼 답을 CPU에서 확인한 것.
    pub verified: Option<Verified>,
}

/// 다 푼 답을 CPU의 `f64` 코드로 확인한 것.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Verified {
    /// 되가져온 전략의 exploitability.
    pub exploitability: f64,
    /// 누적값의 비트로 만든 값. 두 풀이의 값이 같으면 답이 비트 단위로 같다고 본다.
    pub checksum: u64,
}

/// [`solve_observed`](crate::solve_observed)와 같지만 리버를 그래픽카드에서 계산한다.
pub fn solve_on_gpu(
    config: &SpotConfig,
    tuning: Tuning,
    mut observe: impl FnMut(Progress<'_>),
) -> Result<(Solution, GpuReport), GpuError> {
    let started = Instant::now();
    let spot = Spot::new(config)?;
    if spot.board.len() != 3 {
        return Err(GpuError::NotFlop);
    }
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let board = Board::new(spot.board, &layout, &runouts);
    let oop = spot.initial_reach(&layout, Player::Oop);
    let ip = spot.initial_reach(&layout, Player::Ip);
    let street = spot.game_tree();
    // 리버의 자리는 마지막에 답을 되가져올 때까지 건드리지 않는다.
    let mut tables = tables::zeroed(&street, &board);
    let pool = thread_pool(spot.threads);
    let mut game = Game::new(&street, &board, &pool, tuning)?;

    let mut values = [Player::Oop, Player::Ip].map(|player| zeros(layout.width(player)));
    let mut iterations = 0;
    let mut update_time = Duration::ZERO;
    let mut checks = 0.0;
    let exploitability = loop {
        iterations += 1;
        let discount = Discount::at(iterations);
        let update_started = Instant::now();
        for (hero, own, opponent) in [(Player::Oop, &oop, &ip), (Player::Ip, &ip, &oop)] {
            let pass = Pass { hero, discount };
            game.update(pass, &mut tables, own, opponent, &mut values[hero.index()])?;
        }
        update_time += update_started.elapsed();
        observe(Progress::Iterated { iterations });

        let is_last = iterations == spot.max_iterations;
        if is_last || iterations % CHECK_INTERVAL == 0 {
            let clock = Instant::now();
            let exploitability = game.exploitability(&tables, &oop, &ip)?;
            checks += clock.elapsed().as_secs_f64();
            let root = View {
                street: &street,
                board: &board,
                tables: &tables,
            };
            observe(Progress::Checked {
                iterations,
                exploitability,
                first_choice: &first_choice(root, &layout, &spot),
            });
            if is_last || exploitability <= spot.target_exploitability {
                break exploitability;
            }
        }
    };

    let clock = Instant::now();
    pool.install(|| game.rivers.download(&street, &board, &mut tables, false))?;
    let mut report = GpuReport {
        device: game.rivers.device.name.clone(),
        driver: game.rivers.device.driver.clone(),
        setup: game.setup,
        river: game.river,
        upper: update_time.as_secs_f64() - game.river,
        checks,
        download: clock.elapsed().as_secs_f64(),
        busy: game.rivers.busy,
        gpu_bytes: game.rivers.bytes(),
        verified: None,
    };
    drop(game);
    let solution = Solution {
        street,
        tables,
        board,
        pool,
        layout,
        spot,
        exploitability,
        iterations,
        solve_time: started.elapsed(),
        iteration_time: update_time / iterations,
        peak_memory_bytes: memory::peak_memory_bytes(),
    };
    if tuning.verify {
        let root = View {
            street: &solution.street,
            board: &solution.board,
            tables: &solution.tables,
        };
        report.verified = Some(solution.pool.install(|| Verified {
            exploitability: exploitability::exploitability(root, &oop, &ip),
            checksum: checksum(&solution.tables),
        }));
    }
    Ok((solution, report))
}

/// 값과 자리가 모두 같을 때만 같도록 섞은 값.
fn checksum(tables: &[f32]) -> u64 {
    let chunks = tables.par_chunks(1 << 20).enumerate();
    let mixed = chunks.map(|(index, chunk)| {
        chunk.iter().fold(index as u64, |mixed, value| {
            (mixed ^ u64::from(value.to_bits())).wrapping_mul(0x0000_0100_0000_01B3)
        })
    });
    mixed.reduce(|| 0, u64::wrapping_add)
}

/// CPU가 맡는 플랍·턴과 그래픽카드의 리버를 잇는다.
struct Game<'a> {
    street: &'a Street,
    board: &'a Board,
    pool: &'a ThreadPool,
    rivers: Rivers,
    setup: SetupTimes,
    /// 턴 스트리트마다, 끝 지점들의 가치를 이어 담는 곳.
    turn_ends: Vec<f64>,
    /// 턴 스트리트마다의 가치. 플랍의 찬스 노드, 턴 카드 순이다.
    turn_values: Vec<f64>,
    /// 누적값을 갱신하며 리버에 쓴 시간(초).
    river: f64,
}

/// 턴 스트리트 하나에서 순회하는 동안 쓰는 곳들.
struct Turn<'a, 'u, T> {
    street: &'a Street,
    board: &'a Board,
    /// 플랍의 끝 지점에서 이 턴으로 온 도달 확률.
    own_reach: &'a [f64],
    their_reach: &'a [f64],
    tables: T,
    ends: &'a mut [f64],
    values: &'a mut [f64],
    own_upload: &'u mut [f32],
    their_upload: &'u mut [f32],
    first_site: usize,
}

impl<'a> Game<'a> {
    fn new(
        street: &'a Street,
        board: &'a Board,
        pool: &'a ThreadPool,
        tuning: Tuning,
    ) -> Result<Game<'a>, GpuError> {
        let mut setup = SetupTimes::default();
        let rivers = pool.install(|| Rivers::new(street, board, tuning, &mut setup))?;
        let widest = board.width(Player::Oop).max(board.width(Player::Ip));
        let turns = board.runouts().len();
        let ends: usize = street
            .next_streets()
            .iter()
            .map(|turn| turn.routes.ends().len())
            .sum();
        Ok(Game {
            street,
            board,
            pool,
            rivers,
            setup,
            turn_ends: zeros(ends * turns * widest),
            turn_values: zeros(street.next_streets().len() * turns * widest),
            river: 0.0,
        })
    }

    /// [`dcfr::update`]를 플랍에서 부른 것과 같다.
    fn update(
        &mut self,
        pass: Pass,
        tables: &mut [f32],
        own_reach: &[f64],
        their_reach: &[f64],
        out: &mut [f64],
    ) -> Result<(), ClError> {
        let Pass { hero, discount } = pass;
        let (street, board) = (self.street, self.board);
        let Update {
            regrets,
            strategy_sums,
            opponent_regrets,
            below,
        } = Update::new(street, board, hero, tables);
        let own_reaches = street.routes.reaches(hero, regrets, own_reach);
        let their_reaches = street
            .routes
            .reaches(hero.opponent(), opponent_regrets, their_reach);
        let dealt = dealt_reaches(
            street,
            board,
            hero.opponent(),
            &their_reaches,
            their_reach.len(),
        );
        let own = Rows {
            values: &own_reaches,
            width: own_reach.len(),
        };
        let chances = street
            .routes
            .ends()
            .iter()
            .filter(|end| end.terminal().is_none());
        let runouts = tables::runouts(street, board, below);
        let arrivals = chances
            .zip(dealt.chunks_exact(their_reach.len()))
            .map(|(end, their_reach)| (end.reach(hero, own), their_reach));
        let widths = [own_reach.len(), their_reach.len()];
        let sites = self.rivers.sites();
        let mut turns = split_turns(
            runouts,
            arrivals,
            widths,
            &mut self.turn_ends,
            &mut self.turn_values,
            &mut self.rivers.own_upload[..sites * widths[0]],
            &mut self.rivers.their_upload[..sites * widths[1]],
        );
        self.pool.install(|| {
            turns.par_iter_mut().for_each(|turn| {
                let tables = Update::new(turn.street, turn.board, hero, turn.tables);
                let descent = Descent {
                    street: turn.street,
                    board: turn.board,
                    own_reach: turn.own_reach,
                    their_reach: turn.their_reach,
                    ends: turn.ends,
                    own_upload: turn.own_upload,
                    their_upload: turn.their_upload,
                };
                descend(descent, hero, Some(tables.regrets), tables.opponent_regrets);
            });
        });
        // 올려 보낼 배열을 다 채웠으므로 빌린 것을 놓고, 필요한 것만 다시 이어 간다.
        let mut turns: Vec<_> = turns.into_iter().map(Turn::without_uploads).collect();
        let clock = Instant::now();
        self.rivers.run(hero, Some(discount))?;
        self.river += clock.elapsed().as_secs_f64();
        let received = &self.rivers.received;
        self.pool.install(|| {
            turns.par_iter_mut().for_each(|turn| {
                receive(turn.street, turn.ends, received, turn.first_site, widths[0]);
                let tables = Update::new(turn.street, turn.board, hero, turn.tables);
                let mut climb = dcfr::Climb {
                    hero,
                    discount,
                    regrets: tables.regrets,
                    strategy_sums: tables.strategy_sums,
                    ends: turn.ends.chunks_exact(widths[0]),
                };
                climb.node_values(&turn.street.root, turn.own_reach, turn.values);
            });
        });
        drop(turns);
        let their = Rows {
            values: &their_reaches,
            width: their_reach.len(),
        };
        let ends = flop_ends(street, board, hero, their, &self.turn_values, widths[0]);
        let mut climb = dcfr::Climb {
            hero,
            discount,
            regrets,
            strategy_sums,
            ends: ends.chunks_exact(widths[0]),
        };
        climb.node_values(&street.root, own_reach, out);
        Ok(())
    }

    /// [`exploitability::exploitability`]와 같다.
    fn exploitability(&mut self, tables: &[f32], oop: &[f64], ip: &[f64]) -> Result<f64, ClError> {
        let mut compatible = zeros(oop.len());
        self.board
            .compatible_reach(Player::Oop, ip, &mut compatible);
        let pairs = dot(oop, &compatible);
        let oop_value = dot(
            oop,
            &self.best_response(Player::Oop, tables, oop.len(), ip)?,
        );
        let ip_value = dot(ip, &self.best_response(Player::Ip, tables, ip.len(), oop)?);
        Ok((oop_value + ip_value) / pairs / 2.0)
    }

    fn best_response(
        &mut self,
        hero: Player,
        tables: &[f32],
        width: usize,
        their_reach: &[f64],
    ) -> Result<Vec<f64>, ClError> {
        let (street, board) = (self.street, self.board);
        let root = View {
            street,
            board,
            tables,
        };
        let opponent = hero.opponent();
        let their_reaches =
            street
                .routes
                .reaches(opponent, root.strategy_sums(opponent), their_reach);
        let dealt = dealt_reaches(street, board, opponent, &their_reaches, their_reach.len());
        let widths = [width, their_reach.len()];
        let runouts = street.routes.chances().map(|index| {
            let views = root.runouts(index).into_iter();
            views.map(|view| (view.street, view.board, view)).collect()
        });
        let arrivals = dealt
            .chunks_exact(their_reach.len())
            .map(|reach| (&[][..], reach));
        let sites = self.rivers.sites();
        let mut turns = split_turns(
            runouts,
            arrivals,
            widths,
            &mut self.turn_ends,
            &mut self.turn_values,
            &mut self.rivers.own_upload[..sites * widths[0]],
            &mut self.rivers.their_upload[..sites * widths[1]],
        );
        self.pool.install(|| {
            turns.par_iter_mut().for_each(|turn| {
                let table = turn.tables.strategy_sums(opponent);
                let descent = Descent {
                    street: turn.street,
                    board: turn.board,
                    own_reach: turn.own_reach,
                    their_reach: turn.their_reach,
                    ends: turn.ends,
                    own_upload: turn.own_upload,
                    their_upload: turn.their_upload,
                };
                descend(descent, hero, None, table);
            });
        });
        let mut turns: Vec<_> = turns.into_iter().map(Turn::without_uploads).collect();
        self.rivers.run(hero, None)?;
        let received = &self.rivers.received;
        self.pool.install(|| {
            turns.par_iter_mut().for_each(|turn| {
                receive(turn.street, turn.ends, received, turn.first_site, width);
                let mut climb = exploitability::Climb {
                    hero,
                    play: Play::BestResponse,
                    table: turn.tables.strategy_sums(hero),
                    ends: turn.ends.chunks_exact(width),
                };
                climb.node_values(&turn.street.root, turn.values);
            });
        });
        drop(turns);
        let their = Rows {
            values: &their_reaches,
            width: their_reach.len(),
        };
        let ends = flop_ends(street, board, hero, their, &self.turn_values, width);
        let mut climb = exploitability::Climb {
            hero,
            play: Play::BestResponse,
            table: root.strategy_sums(hero),
            ends: ends.chunks_exact(width),
        };
        let mut out = zeros(width);
        climb.node_values(&street.root, &mut out);
        Ok(out)
    }
}

/// 도달 확률을 올린 뒤에도 이어 쓸 부분.
struct Climbing<'a, T> {
    street: &'a Street,
    board: &'a Board,
    own_reach: &'a [f64],
    tables: T,
    ends: &'a mut [f64],
    values: &'a mut [f64],
    first_site: usize,
}

impl<'a, T> Turn<'a, '_, T> {
    fn without_uploads(self) -> Climbing<'a, T> {
        Climbing {
            street: self.street,
            board: self.board,
            own_reach: self.own_reach,
            tables: self.tables,
            ends: self.ends,
            values: self.values,
            first_site: self.first_site,
        }
    }
}

/// [`descend`]에 넘길 것.
struct Descent<'b> {
    street: &'b Street,
    board: &'b Board,
    own_reach: &'b [f64],
    their_reach: &'b [f64],
    ends: &'b mut [f64],
    own_upload: &'b mut [f32],
    their_upload: &'b mut [f32],
}

/// 플랍의 찬스 노드마다, 턴 카드가 깔린 뒤 상대의 도달 확률. 이어 붙인 것이다.
fn dealt_reaches(
    street: &Street,
    board: &Board,
    opponent: Player,
    reaches: &[f64],
    width: usize,
) -> Vec<f64> {
    let rows = Rows {
        values: reaches,
        width,
    };
    let chances = street
        .routes
        .ends()
        .iter()
        .filter(|end| end.terminal().is_none());
    let mut dealt = zeros(street.next_streets().len() * width);
    for (end, dealt) in chances.zip(dealt.chunks_exact_mut(width)) {
        reach_after_deal(end.reach(opponent, rows), board.deals().len(), dealt);
    }
    dealt
}

/// 배열들을 턴 스트리트마다의 부분으로 나눈다. `runouts`는 플랍의 찬스 노드마다, 턴 카드마다의
/// 스트리트와 보드와 누적값이고, `arrivals`는 찬스 노드마다의 도달 확률이다.
fn split_turns<'a, 'u, T>(
    runouts: impl Iterator<Item = Vec<(&'a Street, &'a Board, T)>>,
    arrivals: impl Iterator<Item = (&'a [f64], &'a [f64])>,
    [own_width, their_width]: [usize; 2],
    mut ends: &'a mut [f64],
    mut values: &'a mut [f64],
    mut own_upload: &'u mut [f32],
    mut their_upload: &'u mut [f32],
) -> Vec<Turn<'a, 'u, T>> {
    let mut turns = Vec::new();
    let mut first_site = 0;
    for (runouts, (own_reach, their_reach)) in runouts.zip(arrivals) {
        for (street, board, tables) in runouts {
            let sites = street.next_streets().len();
            let len = street.routes.ends().len() * own_width;
            let enough = "턴 전체만큼 잡았다";
            turns.push(Turn {
                street,
                board,
                own_reach,
                their_reach,
                tables,
                ends: ends.split_off_mut(..len).expect(enough),
                values: values.split_off_mut(..own_width).expect(enough),
                own_upload: own_upload.split_off_mut(..sites * own_width).expect(enough),
                their_upload: their_upload
                    .split_off_mut(..sites * their_width)
                    .expect(enough),
                first_site,
            });
            first_site += sites;
        }
    }
    turns
}

/// 턴 스트리트 하나를 내려가며, 리버로 가는 끝 지점의 도달 확률을 올릴 곳에 적고 핸드가 끝나는
/// 지점의 가치를 구한다. 내 누적값이 없으면 내 도달 확률은 적지 않는다.
fn descend(turn: Descent, hero: Player, own_table: Option<&[f32]>, their_table: &[f32]) {
    let Descent { street, board, .. } = turn;
    let opponent = hero.opponent();
    let routes = &street.routes;
    let their_width = turn.their_reach.len();
    let their_reaches = routes.reaches(opponent, their_table, turn.their_reach);
    let their = Rows {
        values: &their_reaches,
        width: their_width,
    };
    let width = board.width(hero);
    let own_reaches = own_table.map(|table| routes.reaches(hero, table, turn.own_reach));
    let own = own_reaches.as_ref().map(|values| Rows { values, width });
    let mut dealt = scratch(their_width);
    let mut own_upload = turn.own_upload.chunks_exact_mut(width);
    let mut their_upload = turn.their_upload.chunks_exact_mut(their_width);
    for (end, values) in routes.ends().iter().zip(turn.ends.chunks_exact_mut(width)) {
        let reach = end.reach(opponent, their);
        if let Some(terminal) = end.terminal() {
            terminal.values(board, hero, reach, values);
            continue;
        }
        reach_after_deal(reach, board.deals().len(), &mut dealt);
        let out = their_upload.next().expect("찬스 노드마다 하나씩 있다");
        for (out, reach) in out.iter_mut().zip(&*dealt) {
            *out = *reach as f32;
        }
        let out = own_upload.next().expect("찬스 노드마다 하나씩 있다");
        if let Some(own) = own {
            for (out, reach) in out.iter_mut().zip(end.reach(hero, own)) {
                *out = *reach as f32;
            }
        }
    }
}

/// 그래픽카드가 돌려준 가치를 턴의 끝 지점에 옮긴다.
fn receive(street: &Street, ends: &mut [f64], received: &[f32], first_site: usize, width: usize) {
    let is_chance = |end: &End| end.terminal().is_none();
    let chances = street
        .routes
        .ends()
        .iter()
        .zip(ends.chunks_exact_mut(width));
    let sites = received[first_site * width..].chunks_exact(width);
    for ((_, out), values) in chances.filter(|(end, _)| is_chance(end)).zip(sites) {
        for (out, value) in out.iter_mut().zip(values) {
            *out = f64::from(*value);
        }
    }
}

/// 플랍의 끝 지점마다 `hero`의 가치. `turn_values`는 턴 스트리트마다의 가치다.
fn flop_ends(
    street: &Street,
    board: &Board,
    hero: Player,
    their_reaches: Rows,
    turn_values: &[f64],
    width: usize,
) -> Vec<f64> {
    let routes = &street.routes;
    let mut ends = zeros(routes.ends().len() * width);
    let mut branches = turn_values.chunks_exact(board.runouts().len() * width);
    for (end, out) in routes.ends().iter().zip(ends.chunks_exact_mut(width)) {
        match end.terminal() {
            Some(terminal) => {
                terminal.values(board, hero, end.reach(hero.opponent(), their_reaches), out);
            }
            None => {
                let values = branches.next().expect("찬스 노드마다 하나씩 있다");
                add_deals(values, board.deals(), hero, out);
            }
        }
    }
    ends
}

/// 두 풀이의 누적값이 얼마나 다른지.
#[derive(Clone, Copy, Debug, Default)]
pub struct TableDifference {
    /// 차이의 절댓값 중 가장 큰 것.
    pub largest: f64,
    /// 차이의 제곱평균제곱근.
    pub root_mean_square: f64,
    /// 비교 기준이 된 값의 제곱평균제곱근.
    pub scale: f64,
}

/// 스팟을 CPU와 그래픽카드로 `iterations`번씩 반복하고 누적값과 exploitability를 비교한다.
/// `[regret, strategy]`의 차이와 `[CPU, 그래픽카드]`의 exploitability를 돌려준다.
///
/// `together`면 마지막 반복만 비교한다. 그 앞까지는 CPU로 풀고, 같은 누적값에서 출발해 한 번씩
/// 반복한다. 가치가 거의 같은 행동 사이에서 반올림이 증폭되지 않으므로 계산이 같은지만 본다.
pub fn compare_tables(
    config: &SpotConfig,
    tuning: Tuning,
    iterations: u32,
    together: bool,
) -> Result<([TableDifference; 2], [f64; 2]), GpuError> {
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let board = Board::new(spot.board, &layout, &runouts);
    let street = spot.game_tree();
    let reaches = [Player::Oop, Player::Ip].map(|player| spot.initial_reach(&layout, player));
    let pool = thread_pool(spot.threads);
    let mut game = Game::new(&street, &board, &pool, tuning)?;
    let mut tables = [
        tables::zeroed(&street, &board),
        tables::zeroed(&street, &board),
    ];
    let mut values = reaches.each_ref().map(|reach| zeros(reach.len()));
    for iteration in 1..=iterations {
        let discount = Discount::at(iteration);
        let compares = !together || iteration == iterations;
        for hero in [Player::Oop, Player::Ip] {
            let pass = Pass { hero, discount };
            let own = &reaches[hero.index()];
            let opponent = &reaches[hero.opponent().index()];
            let values = &mut values[hero.index()];
            let [cpu, gpu] = &mut tables;
            if together && compares {
                gpu.copy_from_slice(cpu);
                pool.install(|| game.rivers.upload(&street, &board, gpu))?;
            }
            pool.install(|| dcfr::update(&street, &board, pass, cpu, own, opponent, values));
            if compares {
                game.update(pass, gpu, own, opponent, values)?;
            }
        }
    }
    let [oop, ip] = &reaches;
    let on_gpu = game.exploitability(&tables[1], oop, ip)?;
    let [cpu, gpu] = &mut tables;
    let root = View {
        street: &street,
        board: &board,
        tables: cpu,
    };
    let on_cpu = pool.install(|| exploitability::exploitability(root, oop, ip));
    pool.install(|| game.rivers.download(&street, &board, gpu, true))?;
    let mut differences = [TableDifference::default(); 2];
    let mut counts = [0usize; 2];
    compare_street(&street, &board, cpu, gpu, &mut differences, &mut counts);
    for (difference, count) in differences.iter_mut().zip(counts) {
        difference.root_mean_square = (difference.root_mean_square / count as f64).sqrt();
        difference.scale = (difference.scale / count as f64).sqrt();
    }
    Ok((differences, [on_cpu, on_gpu]))
}

/// 제곱의 합을 [`TableDifference`]에 모은다.
fn compare_street(
    street: &Street,
    board: &Board,
    cpu: &mut [f32],
    gpu: &mut [f32],
    differences: &mut [TableDifference; 2],
    counts: &mut [usize; 2],
) {
    for hero in [Player::Oop, Player::Ip] {
        let cpu = Update::new(street, board, hero, cpu);
        let gpu = Update::new(street, board, hero, gpu);
        let pairs = [
            (cpu.regrets, gpu.regrets),
            (cpu.strategy_sums, gpu.strategy_sums),
        ];
        for (kind, (cpu, gpu)) in pairs.into_iter().enumerate() {
            counts[kind] += cpu.len();
            for (cpu, gpu) in cpu.iter().zip(gpu.iter()) {
                let difference = f64::from(*cpu) - f64::from(*gpu);
                let total = &mut differences[kind];
                total.largest = total.largest.max(difference.abs());
                total.root_mean_square += difference * difference;
                total.scale += f64::from(*cpu) * f64::from(*cpu);
            }
        }
    }
    let cpu = Update::new(street, board, Player::Oop, cpu).below;
    let gpu = Update::new(street, board, Player::Oop, gpu).below;
    let pairs = tables::runouts(street, board, cpu).zip(tables::runouts(street, board, gpu));
    for (cpu, gpu) in pairs {
        for ((street, board, cpu), (_, _, gpu)) in cpu.into_iter().zip(gpu) {
            compare_street(street, board, cpu, gpu, differences, counts);
        }
    }
}

/// 그래픽카드로 구한 `player`의 에퀴티. 벳하지 않고 남은 카드를 모두 깔아 쇼다운할 때의 승률이고
/// 레인지에 적은 순서다. 맞붙을 상대 콤보가 없으면 `None`이다.
pub fn equities_on_gpu(
    config: &SpotConfig,
    tuning: Tuning,
    player: Player,
) -> Result<Vec<Option<f64>>, GpuError> {
    let spot = Spot::new(config)?;
    if spot.board.len() != 3 {
        return Err(GpuError::NotFlop);
    }
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let board = Board::new(spot.board, &layout, &runouts);
    // 남은 칩이 없으면 카드만 깔리고 쇼다운한다. 이기면 시작 팟의 절반을 얻는다.
    let street = crate::tree::game_tree(&BetTree::default(), 0.0, 3, None);
    let tables = tables::zeroed(&street, &board);
    let pool = thread_pool(spot.threads);
    let mut game = Game::new(&street, &board, &pool, tuning)?;
    let width = layout.width(player);
    let opponent = spot.initial_reach(&layout, player.opponent());
    let values = game.best_response(player, &tables, width, &opponent)?;
    let mut compatible = zeros(width);
    board.compatible_reach(player, &opponent, &mut compatible);
    Ok(layout
        .slots(player)
        .iter()
        .map(|&slot| {
            let against = compatible[slot];
            (against > 0.0).then(|| values[slot] / against + 0.5)
        })
        .collect())
}
