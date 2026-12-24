//! 리버의 누적값을 그래픽카드 메모리에 두고 리버 전체를 한꺼번에 계산한다.
//!
//! 턴에서 다음 카드가 깔리는 지점(플랍의 찬스 노드, 턴 카드, 턴의 찬스 노드로 정해진다)을 **자리
//! (site)** 라고 부른다. CPU는 자리마다 두 플레이어의 도달 확률을 넘기고, 리버 카드 전부의 가치를
//! 합한 값을 돌려받는다. 그래서 오가는 양은 콤보 수에 자리 수를 곱한 만큼뿐이다.
//!
//! 누적값의 배치는 CPU의 [`tables`](crate::tables)와 다르다. 플레이어와 종류(regret, strategy)마다
//! 버퍼 하나이고, 그 안에서 베팅 줄기, 보드, 액션, 콤보 순이다. 행의 간격은 32의 배수라 작업 32개가
//! 한 번에 읽는 범위가 캐시 줄 하나에 들어맞는다.

use rayon::prelude::*;

use super::GpuError;
use super::opencl::{Buffer, ClError, Device, Kernel, Staging, Ticket};
use super::source::{COMMON_ARGS, Group, KernelSpec, Mode, signature, sum_source};
use crate::board::Board;
use crate::dcfr::Discount;
use crate::spot::Player;
use crate::symmetry::Mirror;
use crate::tables::{self, Update};
use crate::tree::Street;

const PLAYERS: [Player; 2] = [Player::Oop, Player::Ip];

/// 한 번에 나란히 실행되는 작업의 수. 행의 간격을 여기에 맞춘다.
const WARP: usize = 32;

/// 플레이어 하나가 리버 보드마다 가진 콤보와 누적값.
struct Seat {
    /// 보드마다 `[시작 칸, 콤보 수, 행 간격, 턴 카드의 순번]`.
    boards: Buffer<[u32; 4]>,
    /// 콤보마다 칸 번호.
    slots: Buffer<u32>,
    /// 상대로서, 콤보마다 카드별 누적합에서 두 카드의 자리.
    places: Buffer<u32>,
    /// 상대로서, 보드마다 카드별 누적합에서 카드 52장이 시작하는 자리와 끝.
    cards: Buffer<u16>,
    /// 내 콤보마다 상대의 누적합에서 읽을 자리. 보드마다 다섯 행이다.
    versus: Buffer<u32>,
    /// 보드마다, 칸마다 보드 순서로 몇 번째인지. 보드와 겹치면 `u16::MAX`.
    places_by_slot: Buffer<u16>,
    /// 수트를 바꾸는 방법마다, 칸마다 바꾼 콤보의 칸. 첫 번째는 바꾸지 않는 것이다.
    mirrors: Buffer<u16>,
    /// 베팅 줄기 하나가 가진 행 하나의 길이. 모든 보드의 행 간격을 더한 것이다.
    row_len: usize,
    regrets: Buffer<f32>,
    sums: Buffer<f32>,
}

/// 다시 읽지 않지만, 커널이 참조하는 동안 살아 있어야 하는 버퍼들.
type Held = Vec<Box<dyn std::any::Any + Send + Sync>>;

/// 모양이 같은 베팅 줄기들.
struct Class {
    /// 플레이어마다, 갱신하는 커널과 best response 커널.
    kernels: [[Kernel; 2]; 2],
    /// 실행할 작업 묶음의 수.
    groups: usize,
    group: Group,
    /// 커널이 참조하는 버퍼들. 커널보다 오래 살아야 한다.
    _held: Held,
}

/// 베팅 줄기 하나. 플랍과 턴의 액션을 정하면 하나로 정해진다.
struct Line {
    /// 플레이어마다, 누적값 버퍼에서 시작하는 칸.
    bases: [usize; 2],
    /// 플레이어마다, 액션 수의 합.
    rows: [usize; 2],
}

pub(crate) struct Rivers {
    seats: [Seat; 2],
    lines: Vec<Line>,
    classes: Vec<Class>,
    /// 플레이어마다, 리버 카드를 합하는 커널.
    sums: [Kernel; 2],
    sites: usize,
    widths: [usize; 2],
    own_reach: Buffer<f32>,
    their_reach: Buffer<f32>,
    totals: Buffer<f32>,
    /// 자리마다의 도달 확률을 넘기는 곳. 칸 순서다.
    pub(crate) own_upload: Staging<f32>,
    pub(crate) their_upload: Staging<f32>,
    /// 자리마다의 가치를 돌려받는 곳. 칸 순서다.
    pub(crate) received: Staging<f32>,
    /// 줄기와 보드마다의 가치, 합할 때 쓰는 표들. 커널이 참조한다.
    _held: Held,
    /// 그래픽카드가 계산한 시간(초). 시간을 재도록 열었을 때만 는다.
    pub(crate) busy: f64,
    timed: bool,
    bytes: u64,
    /// 위의 버퍼와 커널이 모두 사라진 뒤에 닫도록 맨 끝에 둔다.
    pub(crate) device: Device,
}

/// 리버 보드 하나를 한 플레이어 쪽에서 본 것.
struct SeatBoard {
    slots: Vec<u32>,
    places: Vec<u32>,
    cards: [u16; 64],
    /// 다섯 행을 차례로 담은 것. 행의 길이는 콤보 수다.
    versus: [Vec<u32>; 5],
}

/// 리버 보드 하나의 두 플레이어 쪽 표를 만든다.
fn seat_boards(board: &Board) -> [SeatBoard; 2] {
    let held = PLAYERS.map(|player| board.held(player).collect::<Vec<_>>());
    // 플레이어마다 카드별 누적합의 배치. 카드마다 0 하나와 그 카드를 쓰는 콤보들이 이어진다.
    let counts = held.each_ref().map(|held| {
        let mut counts = [0u16; 52];
        for (_, cards, _) in held {
            for &card in cards {
                counts[usize::from(card)] += 1;
            }
        }
        counts
    });
    let starts = counts.map(|counts| {
        let mut starts = [0u16; 64];
        for card in 0..52 {
            starts[card + 1] = starts[card] + counts[card] + 1;
        }
        for start in 53..64 {
            starts[start] = starts[52];
        }
        starts
    });
    let places = [0, 1].map(|player: usize| {
        let mut next = starts[player];
        let place = |&(_, cards, _): &(usize, [u8; 2], u32)| {
            cards.map(|card| {
                let next = &mut next[usize::from(card)];
                *next += 1;
                *next
            })
        };
        held[player].iter().map(place).collect::<Vec<[u16; 2]>>()
    });
    [0, 1].map(|player: usize| {
        let rival = 1 - player;
        let mut same = vec![0u16; 52 * 52];
        for ((_, cards, _), places) in held[rival].iter().zip(&places[rival]) {
            same[usize::from(cards[0]) * 52 + usize::from(cards[1])] = places[0];
        }
        let mut versus: [Vec<u32>; 5] = std::array::from_fn(|_| Vec::new());
        let pack = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        // 약한 순으로 훑으며 상대의 콤보를 카드마다 센다.
        let mut below = [0u16; 52];
        let mut weaker = 0;
        let mut own = held[player].iter().peekable();
        while let Some(&&(_, _, tie)) = own.peek() {
            while weaker < held[rival].len() && held[rival][weaker].2 < tie {
                for card in held[rival][weaker].1 {
                    below[usize::from(card)] += 1;
                }
                weaker += 1;
            }
            let mut through = below;
            let mut no_stronger = weaker;
            while no_stronger < held[rival].len() && held[rival][no_stronger].2 == tie {
                for card in held[rival][no_stronger].1 {
                    through[usize::from(card)] += 1;
                }
                no_stronger += 1;
            }
            while let Some((_, cards, _)) = own.next_if(|combo| combo.2 == tie) {
                let [first, second] = cards.map(usize::from);
                let start = |card: usize| starts[rival][card];
                versus[0].push(pack(weaker as u16, no_stronger as u16));
                for (row, card) in [(1, first), (2, second)] {
                    versus[row].push(pack(start(card) + below[card], start(card) + through[card]));
                }
                versus[3].push(pack(
                    start(first) + counts[rival][first],
                    start(second) + counts[rival][second],
                ));
                versus[4].push(u32::from(same[first * 52 + second]));
            }
        }
        SeatBoard {
            slots: held[player].iter().map(|combo| combo.0 as u32).collect(),
            places: places[player]
                .iter()
                .map(|&[low, high]| pack(low, high))
                .collect(),
            cards: starts[player],
            versus,
        }
    })
}

/// 설정하는 데 걸린 시간(초).
#[derive(Clone, Copy, Debug, Default)]
pub struct SetupTimes {
    /// 장치를 여는 시간.
    pub open: f64,
    /// 보드마다의 표를 만들고 올리는 시간.
    pub boards: f64,
    /// GPU 코드를 번역하는 시간.
    pub build: f64,
    /// 누적값 버퍼를 잡고 0으로 채우는 시간.
    pub tables: f64,
}

/// 작업 묶음의 모양을 바꿔 가며 재기 위한 설정.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tuning {
    /// 묶음의 크기. 없으면 콤보 수에 맞춘다.
    pub group: Option<usize>,
    /// 한꺼번에 누적합을 만드는 줄의 수.
    pub lanes: Option<usize>,
    /// 명령마다 걸린 시간을 잰다.
    pub timed: bool,
    /// 만든 GPU 코드를 이 파일에 남긴다.
    pub dump: Option<&'static str>,
    /// 다 푼 답을 CPU에서 확인한다. 걸린 시간은 풀이 시간에 넣지 않는다.
    pub verify: bool,
}

impl Rivers {
    /// `street`와 `board`는 플랍의 것이다.
    pub(crate) fn new(
        street: &Street,
        board: &Board,
        tuning: Tuning,
        times: &mut SetupTimes,
    ) -> Result<Rivers, GpuError> {
        let clock = std::time::Instant::now();
        let device = Device::open(tuning.timed)?;
        times.open = clock.elapsed().as_secs_f64();

        let clock = std::time::Instant::now();
        let turns = board.runouts();
        let widths = PLAYERS.map(|player| board.width(player));
        // 리버 보드에 턴 카드 순으로 번호를 붙인다.
        let rivers: Vec<(usize, &Board)> = turns
            .iter()
            .enumerate()
            .flat_map(|(turn, board)| board.runouts().iter().map(move |board| (turn, board)))
            .collect();
        let described: Vec<[SeatBoard; 2]> = rivers
            .par_iter()
            .map(|(_, board)| seat_boards(board))
            .collect();
        let held = PLAYERS.map(|player| {
            let counts = rivers.iter().map(|(_, board)| board.width(player));
            counts.max().unwrap_or(0)
        });

        // 찬스 노드가 여럿이라도 보드의 표는 같다. 줄기마다 행의 수만 다르다.
        let mut row_lens = [0; 2];
        let seat_tables = [0, 1].map(|player: usize| {
            let mut boards = Vec::with_capacity(rivers.len());
            let mut offset = 0;
            for ((turn, _), seats) in rivers.iter().zip(&described) {
                let count = seats[player].slots.len();
                let stride = count.next_multiple_of(WARP);
                boards.push([offset as u32, count as u32, stride as u32, *turn as u32]);
                offset += stride;
            }
            row_lens[player] = offset;
            boards
        });
        let mut lines = Vec::new();
        let mut table_lens = [0; 2];
        let mut classes: Vec<(String, Vec<usize>, &Street)> = Vec::new();
        // 자리는 플랍의 찬스 노드, 턴 카드, 턴의 찬스 노드 순이다. 줄기마다 턴 카드별 자리를 적는다.
        let mut line_sites: Vec<Vec<u32>> = Vec::new();
        let mut site_lines = Vec::new();
        for turn_street in street.next_streets() {
            let first_site = site_lines.len();
            let branches = turn_street.next_streets();
            for (branch, river) in branches.iter().enumerate() {
                let line = lines.len();
                let rows = PLAYERS.map(|player| river.rows(player));
                lines.push(Line {
                    bases: table_lens,
                    rows,
                });
                for player in 0..2 {
                    table_lens[player] += rows[player] * row_lens[player];
                }
                let shape = signature(&river.root);
                match classes.iter_mut().find(|(other, ..)| *other == shape) {
                    Some((_, members, _)) => members.push(line),
                    None => classes.push((shape, vec![line], river)),
                }
                line_sites.push(
                    (0..turns.len())
                        .map(|turn| (first_site + turn * branches.len() + branch) as u32)
                        .collect(),
                );
            }
            for turn in 0..turns.len() {
                for branch in 0..branches.len() {
                    site_lines.push((turn, lines.len() - branches.len() + branch));
                }
            }
        }
        let river_streets: Vec<&Street> = street
            .next_streets()
            .iter()
            .flat_map(|turn| turn.next_streets())
            .collect();

        // 수트를 바꾸는 방법. 0번은 바꾸지 않는 것이다.
        let mut mirrors: Vec<*const Mirror> = Vec::new();
        let mut mirror_slots = widths.map(|width| (0..width as u16).collect::<Vec<u16>>());
        let mut deals = Vec::new();
        let mut first_board = 0;
        for turn in turns {
            for deal in turn.deals() {
                let mirror = match &deal.mirror {
                    None => 0,
                    Some(mirror) => {
                        let address = std::sync::Arc::as_ptr(mirror);
                        match mirrors.iter().position(|&known| known == address) {
                            Some(index) => index + 1,
                            None => {
                                mirrors.push(address);
                                for (slots, player) in mirror_slots.iter_mut().zip(PLAYERS) {
                                    slots.extend(mirror.slots(player).iter().map(|&s| s as u16));
                                }
                                mirrors.len()
                            }
                        }
                    }
                };
                deals.push([(first_board + deal.computed) as u32, mirror as u32]);
            }
            first_board += turn.runouts().len();
        }
        let river_cards = turns.first().map_or(0, |turn| turn.deals().len());

        // 메모리를 넘기면 드라이버가 램을 대신 써서 조용히 느려지므로 먼저 확인한다.
        let largest = 4 * table_lens[0].max(table_lens[1]) as u64;
        let needed = 2 * 4 * (table_lens[0] + table_lens[1]) as u64;
        for (needed, available) in [(largest, device.max_buffer), (needed, device.memory)] {
            if needed > available {
                return Err(GpuError::OutOfMemory { needed, available });
            }
        }

        let mut seat_tables = seat_tables.into_iter();
        let mut mirror_slots = mirror_slots.into_iter();
        let mut seat = |player: usize| -> Result<Seat, ClError> {
            let boards = seat_tables.next().expect("플레이어마다 하나씩 있다");
            let row_len = row_lens[player];
            let width = widths[player];
            let mut slots = vec![0u32; row_len];
            let mut places = vec![0u32; row_len];
            let mut cards = vec![0u16; rivers.len() * 64];
            let mut versus = vec![0u32; row_len * 5];
            let mut by_slot = vec![u16::MAX; rivers.len() * width];
            for (index, (seats, &[offset, _, stride, _])) in
                described.iter().zip(&boards).enumerate()
            {
                let seat = &seats[player];
                let (offset, stride) = (offset as usize, stride as usize);
                slots[offset..][..seat.slots.len()].copy_from_slice(&seat.slots);
                places[offset..][..seat.places.len()].copy_from_slice(&seat.places);
                cards[index * 64..][..64].copy_from_slice(&seat.cards);
                for (row, values) in seat.versus.iter().enumerate() {
                    versus[offset * 5 + row * stride..][..values.len()].copy_from_slice(values);
                }
                for (place, &slot) in seat.slots.iter().enumerate() {
                    by_slot[index * width + slot as usize] = place as u16;
                }
            }
            Ok(Seat {
                boards: device.upload(&boards)?,
                slots: device.upload(&slots)?,
                places: device.upload(&places)?,
                cards: device.upload(&cards)?,
                versus: device.upload(&versus)?,
                places_by_slot: device.upload(&by_slot)?,
                mirrors: device.upload(&mirror_slots.next().expect("플레이어마다 하나씩 있다"))?,
                row_len,
                regrets: device.zeroed(table_lens[player])?,
                sums: device.zeroed(table_lens[player])?,
            })
        };
        let seats = [seat(0)?, seat(1)?];
        let deals = device.upload(&deals)?;
        let site_tables = [0, 1].map(|player| {
            site_lines
                .iter()
                .map(|&(turn, line)| [turn as u32, (line * row_lens[player]) as u32])
                .collect::<Vec<_>>()
        });
        let site_tables = [
            device.upload(&site_tables[0])?,
            device.upload(&site_tables[1])?,
        ];
        let sites = site_lines.len();
        let widest = widths[0].max(widths[1]);
        let own_reach = device.zeroed(sites * widest)?;
        let their_reach = device.zeroed(sites * widest)?;
        let values = device.zeroed::<f32>(lines.len() * row_lens[0].max(row_lens[1]))?;
        let totals = device.zeroed(sites * widest)?;
        times.boards = clock.elapsed().as_secs_f64();

        let clock = std::time::Instant::now();
        let most = held[0].max(held[1]);
        let group = choose_group(most, &device, tuning);
        let mut source = String::new();
        for (index, (_, members, river)) in classes.iter().enumerate() {
            for hero in PLAYERS {
                for mode in [Mode::Update, Mode::BestResponse] {
                    let spec = KernelSpec {
                        name: &kernel_name(index, hero, mode),
                        street: river,
                        hero,
                        mode,
                        group,
                        lines: members.len(),
                        turns: turns.len(),
                        widths,
                        held,
                    };
                    source.push_str(&spec.source());
                }
            }
        }
        for player in PLAYERS {
            let name = format!("sum{}", player.index());
            source.push_str(&sum_source(&name, widths[player.index()], river_cards));
        }
        if let Some(path) = tuning.dump {
            std::fs::write(path, &source).expect("GPU 코드를 파일에 쓰지 못했습니다");
        }
        let program = device.build(&source, "-cl-std=CL1.2 -cl-mad-enable -cl-no-signed-zeros")?;
        times.build = clock.elapsed().as_secs_f64();

        let clock = std::time::Instant::now();
        let mut built = Vec::new();
        for (index, (_, members, _)) in classes.iter().enumerate() {
            let member_lines = [0, 1].map(|hero: usize| {
                members
                    .iter()
                    .map(|&line| {
                        let bases = lines[line].bases;
                        [
                            bases[hero] as u32,
                            bases[1 - hero] as u32,
                            (line * row_lens[hero]) as u32,
                            0,
                        ]
                    })
                    .collect::<Vec<_>>()
            });
            let member_lines = [
                device.upload(&member_lines[0])?,
                device.upload(&member_lines[1])?,
            ];
            let member_sites: Vec<u32> = members
                .iter()
                .flat_map(|&line| line_sites[line].iter().copied())
                .collect();
            let member_sites = device.upload(&member_sites)?;
            let stakes = PLAYERS.map(|hero| {
                let ends = members
                    .iter()
                    .flat_map(|&line| river_streets[line].routes.ends());
                ends.map(|end| {
                    let terminal = end.terminal().expect("리버에서는 핸드가 끝난다");
                    terminal.payoff(hero).1 as f32
                })
                .collect::<Vec<_>>()
            });
            let stakes = [device.upload(&stakes[0])?, device.upload(&stakes[1])?];
            let kernel = |hero: Player, mode: Mode| -> Result<Kernel, ClError> {
                let own = &seats[hero.index()];
                let their = &seats[hero.opponent().index()];
                let mut kernel = program.kernel(&kernel_name(index, hero, mode))?;
                kernel.buffer(0, &own.boards)?;
                kernel.buffer(1, &their.boards)?;
                kernel.buffer(2, &own.versus)?;
                kernel.buffer(3, &own.slots)?;
                kernel.buffer(4, &their.slots)?;
                kernel.buffer(5, &their.places)?;
                kernel.buffer(6, &their.cards)?;
                kernel.buffer(7, &member_lines[hero.index()])?;
                kernel.buffer(8, &member_sites)?;
                kernel.buffer(9, &stakes[hero.index()])?;
                kernel.buffer(10, &their_reach)?;
                match mode {
                    Mode::Update => kernel.buffer(11, &their.regrets)?,
                    Mode::BestResponse => kernel.buffer(11, &their.sums)?,
                }
                kernel.buffer(12, &values)?;
                if mode == Mode::Update {
                    kernel.buffer(COMMON_ARGS, &own_reach)?;
                    kernel.buffer(COMMON_ARGS + 1, &own.regrets)?;
                    kernel.buffer(COMMON_ARGS + 2, &own.sums)?;
                }
                Ok(kernel)
            };
            let kernels = [
                [
                    kernel(Player::Oop, Mode::Update)?,
                    kernel(Player::Oop, Mode::BestResponse)?,
                ],
                [
                    kernel(Player::Ip, Mode::Update)?,
                    kernel(Player::Ip, Mode::BestResponse)?,
                ],
            ];
            built.push(Class {
                kernels,
                groups: members.len() * rivers.len(),
                group,
                _held: vec![
                    Box::new(member_lines),
                    Box::new(member_sites),
                    Box::new(stakes),
                ],
            });
        }
        let sum = |player: usize| -> Result<Kernel, ClError> {
            let mut kernel = program.kernel(&format!("sum{player}"))?;
            kernel.buffer(0, &values)?;
            kernel.buffer(1, &seats[player].boards)?;
            kernel.buffer(2, &seats[player].places_by_slot)?;
            kernel.buffer(3, &seats[player].mirrors)?;
            kernel.buffer(4, &deals)?;
            kernel.buffer(5, &site_tables[player])?;
            kernel.buffer(6, &totals)?;
            Ok(kernel)
        };
        let sums = [sum(0)?, sum(1)?];
        let own_upload = device.staging(sites * widest)?;
        let their_upload = device.staging(sites * widest)?;
        let received = device.staging(sites * widest)?;
        device.finish()?;
        times.tables = clock.elapsed().as_secs_f64();

        let seat_bytes = |seat: &Seat| {
            seat.boards.bytes()
                + seat.slots.bytes()
                + seat.places.bytes()
                + seat.cards.bytes()
                + seat.versus.bytes()
                + seat.places_by_slot.bytes()
                + seat.mirrors.bytes()
                + seat.regrets.bytes()
                + seat.sums.bytes()
        };
        let bytes = seats.iter().map(seat_bytes).sum::<usize>()
            + own_reach.bytes()
            + their_reach.bytes()
            + values.bytes()
            + totals.bytes();
        Ok(Rivers {
            device,
            seats,
            lines,
            classes: built,
            sums,
            sites,
            widths,
            own_reach,
            their_reach,
            totals,
            own_upload,
            their_upload,
            received,
            _held: vec![Box::new(values), Box::new(deals), Box::new(site_tables)],
            busy: 0.0,
            timed: tuning.timed,
            bytes: bytes as u64,
        })
    }

    /// 그래픽카드 메모리에 잡은 바이트 수.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 올려 둔 도달 확률로 리버 전체에서 `hero`의 가치를 구해 [`Rivers::received`]에 담는다.
    /// `discount`가 있으면 `hero`의 누적값을 갱신하고, 없으면 best response의 가치를 구한다.
    pub(crate) fn run(&mut self, hero: Player, discount: Option<Discount>) -> Result<(), ClError> {
        let widths = [hero, hero.opponent()].map(|player| self.widths[player.index()]);
        let [own, their] = widths.map(|width| self.sites * width);
        self.device
            .write(&self.their_reach, 0, &self.their_upload[..their])?;
        if discount.is_some() {
            self.device
                .write(&self.own_reach, 0, &self.own_upload[..own])?;
        }
        let mut tickets: Vec<Ticket> = Vec::new();
        for class in &mut self.classes {
            let kernel = &mut class.kernels[hero.index()][usize::from(discount.is_none())];
            if let Some(discount) = discount {
                let factors = [
                    discount.positive_regret,
                    discount.negative_regret,
                    discount.strategy,
                ];
                for (index, factor) in factors.into_iter().enumerate() {
                    kernel.number(COMMON_ARGS + 3 + index, factor as f32)?;
                }
            }
            let size = class.group.size;
            let global = [class.groups * size, 1, 1];
            tickets.push(self.device.run(kernel, global, Some([size, 1, 1]))?);
        }
        let global = [widths[0], self.sites, 1];
        tickets.push(self.device.run(&self.sums[hero.index()], global, None)?);
        self.device.flush()?;
        self.device
            .read(&self.totals, 0, &mut self.received[..own])?;
        if self.timed {
            for ticket in &tickets {
                self.busy += ticket.seconds()?;
            }
        }
        Ok(())
    }

    /// 그래픽카드의 누적값을 CPU의 배치로 `tables`에 옮긴다. `street`와 `board`는 플랍의 것이다.
    /// `regrets`가 아니면 전략의 누적값만 옮긴다. 풀이가 끝난 뒤의 조회에는 전략만 쓰인다.
    pub(crate) fn download(
        &self,
        street: &Street,
        board: &Board,
        tables: &mut [f32],
        regrets: bool,
    ) -> Result<(), ClError> {
        self.transfer(street, board, tables, regrets, false)
    }

    /// [`Rivers::download`]의 반대. 누적값 전부를 그래픽카드에 올린다.
    pub(crate) fn upload(
        &self,
        street: &Street,
        board: &Board,
        tables: &mut [f32],
    ) -> Result<(), ClError> {
        self.transfer(street, board, tables, true, true)
    }

    fn transfer(
        &self,
        street: &Street,
        board: &Board,
        tables: &mut [f32],
        regrets: bool,
        to_device: bool,
    ) -> Result<(), ClError> {
        // 줄기마다, 보드마다 CPU 쪽의 자리.
        let below = Update::new(street, board, Player::Oop, tables).below;
        let mut targets: Vec<Vec<(&Street, &Board, &mut [f32])>> = Vec::new();
        for turns in tables::runouts(street, board, below) {
            let mut lines: Vec<Vec<_>> = Vec::new();
            for (turn_street, turn_board, turn_tables) in turns {
                let below = Update::new(turn_street, turn_board, Player::Oop, turn_tables).below;
                let branches = tables::runouts(turn_street, turn_board, below);
                for (branch, rivers) in branches.enumerate() {
                    if lines.len() <= branch {
                        lines.push(Vec::new());
                    }
                    lines[branch].extend(rivers);
                }
            }
            targets.extend(lines);
        }
        let boards = self.board_rows()?;
        let longest = self
            .lines
            .iter()
            .flat_map(|line| (0..2).map(|player| line.rows[player] * self.seats[player].row_len))
            .max()
            .unwrap_or(0);
        let mut staging = self.device.staging::<f32>(longest)?;
        for (line, targets) in self.lines.iter().zip(&mut targets) {
            for player in PLAYERS {
                let index = player.index();
                let (rows, seat) = (line.rows[index], &self.seats[index]);
                let len = rows * seat.row_len;
                let kinds = [(&seat.regrets, true), (&seat.sums, false)];
                for (buffer, is_regret) in kinds.into_iter().filter(|kind| regrets || !kind.1) {
                    if !to_device {
                        self.device
                            .read(buffer, line.bases[index], &mut staging[..len])?;
                    }
                    // 보드마다 이어진 행들이라, 올릴 곳을 보드별로 나눌 수 있다.
                    let mut rest = &mut staging[..len];
                    let mut parts = Vec::with_capacity(targets.len());
                    for (target, &[_, count, stride, _]) in targets.iter_mut().zip(&boards[index]) {
                        let part;
                        (part, rest) = rest.split_at_mut(stride as usize * rows);
                        parts.push((target, part, count as usize, stride as usize));
                    }
                    parts
                        .into_par_iter()
                        .for_each(|(target, part, count, stride)| {
                            let (street, board, tables) = target;
                            let own = Update::new(street, board, player, tables);
                            let table = if is_regret {
                                own.regrets
                            } else {
                                own.strategy_sums
                            };
                            if count == 0 {
                                return;
                            }
                            let pairs = table
                                .chunks_exact_mut(count)
                                .zip(part.chunks_exact_mut(stride));
                            for (on_cpu, on_gpu) in pairs {
                                if to_device {
                                    on_gpu[..count].copy_from_slice(on_cpu);
                                } else {
                                    on_cpu.copy_from_slice(&on_gpu[..count]);
                                }
                            }
                        });
                    if to_device {
                        self.device
                            .write(buffer, line.bases[index], &staging[..len])?;
                    }
                }
            }
        }
        Ok(())
    }

    fn board_rows(&self) -> Result<[Vec<[u32; 4]>; 2], ClError> {
        let mut rows = [Vec::new(), Vec::new()];
        for (rows, seat) in rows.iter_mut().zip(&self.seats) {
            rows.resize(seat.boards.bytes() / size_of::<[u32; 4]>(), [0; 4]);
            self.device.read(&seat.boards, 0, rows)?;
        }
        Ok(rows)
    }

    /// 자리의 수.
    pub(crate) fn sites(&self) -> usize {
        self.sites
    }
}

fn kernel_name(class: usize, hero: Player, mode: Mode) -> String {
    let mode = match mode {
        Mode::Update => "update",
        Mode::BestResponse => "best",
    };
    format!("{mode}{class}_{}", hero.index())
}

/// 보드 하나의 콤보가 `most`개 이하일 때의 작업 묶음.
fn choose_group(most: usize, device: &Device, tuning: Tuning) -> Group {
    // 콤보가 많으면 작업 하나가 둘씩 맡는다. 묶음이 이보다 크면 서로 기다리는 시간이 늘어난다.
    let hands = most.div_ceil(640).max(1);
    let fitted = most.div_ceil(hands).next_multiple_of(WARP).max(WARP);
    let size = tuning.group.unwrap_or(fitted).min(device.max_group);
    let mut group = Group {
        size,
        hands: most.div_ceil(size).max(1),
        lanes: tuning.lanes.unwrap_or(6),
    };
    while group.lanes > 1 && group.local_bytes(most) as u64 > device.local_memory {
        group.lanes -= 1;
    }
    group
}
