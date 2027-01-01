//! 리버의 베팅 모양 하나를 통째로 계산하는 GPU 코드를 만든다.
//!
//! 작업 묶음(work-group) 하나가 보드 하나의 베팅 줄기 하나를 맡고, 그 안의 작업(work-item)이 콤보를
//! 나눠 맡는다. 같은 작업이 상대의 콤보와 내 콤보를 번갈아 맡는다.
//!
//! 1. 상대의 콤보로서, 상대가 누적값대로 행동할 때 줄(lane)마다의 도달 확률을 구한다.
//! 2. 줄 몇 개를 묶음 안의 메모리에 모아 누적합 두 가지를 만든다. 하나는 핸드 랭크가 약한 순,
//!    하나는 카드마다 그 카드를 쓰는 콤보만 약한 순으로 더한 것이다.
//! 3. 내 콤보로서, 누적합에서 종료 노드마다의 가치를 꺼낸다. 줄이 남았으면 2로 돌아간다.
//! 4. 트리를 거꾸로 올라오며 가치를 구하고 누적값을 갱신한다.
//!
//! 트리의 모양을 미리 알므로 순회를 모두 펼쳐 쓴다. 도달 확률과 가치가 레지스터에만 머물러,
//! 그래픽카드 메모리로 오가는 것은 거의 누적값뿐이다.

use std::fmt::Write;

use crate::board::Lane;
use crate::spot::Player;
use crate::tree::{Decision, Node, Street};

/// 한 번의 순회에서 `hero`가 할 일.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    /// 누적값을 갱신한다.
    Update,
    /// 상대의 평균 전략에 맞서 콤보마다 가장 가치가 큰 행동을 고른다. 누적값은 그대로 둔다.
    BestResponse,
}

/// 작업 묶음의 모양.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Group {
    /// 작업의 수.
    pub(crate) size: usize,
    /// 작업 하나가 맡는 콤보의 수.
    pub(crate) hands: usize,
    /// 한꺼번에 누적합을 만드는 줄의 수.
    pub(crate) lanes: usize,
}

/// 핸드 랭크 순의 누적합 하나를 나눠 더하는 조각의 최대 수.
const BLOCKS: usize = 32;

impl Group {
    /// 보드 하나에 상대의 콤보가 `rivals`개 이하일 때 줄 하나에 드는 `float`의 수.
    fn lane_room(rivals: usize) -> [usize; 2] {
        // 홀수로 잡으면 나란한 줄의 같은 칸이 메모리 뱅크 32개에 흩어진다.
        [rivals + 1, 2 * rivals + 52].map(|len| len | 1)
    }

    /// 묶음 하나가 쓰는 공유 메모리의 바이트 수.
    pub(crate) fn local_bytes(&self, rivals: usize) -> usize {
        let lane = Group::lane_room(rivals).iter().sum::<usize>() + BLOCKS;
        self.lanes * lane * size_of::<f32>()
    }
}

/// 만들 커널 하나.
pub(crate) struct KernelSpec<'a> {
    pub(crate) name: &'a str,
    pub(crate) street: &'a Street,
    pub(crate) hero: Player,
    pub(crate) mode: Mode,
    pub(crate) group: Group,
    /// 이 모양인 베팅 줄기의 수.
    pub(crate) lines: usize,
    /// 대표 턴 카드의 수.
    pub(crate) turns: usize,
    /// 플레이어마다, 칸 순서인 배열의 길이.
    pub(crate) widths: [usize; 2],
    /// 플레이어마다, 리버 보드 하나에 있는 콤보 수의 최댓값.
    pub(crate) held: [usize; 2],
}

/// [`KernelSpec`]의 커널이 받는 인자. 순서대로다.
pub(crate) const COMMON_ARGS: usize = 13;

impl KernelSpec<'_> {
    pub(crate) fn source(&self) -> String {
        let hero = self.hero.index();
        let rival = self.hero.opponent().index();
        let mut writer = Writer {
            text: String::new(),
            hero: self.hero,
            mode: self.mode,
            next_end: 0,
            next_name: 0,
        };
        writer.kernel(self, hero, rival);
        writer.text
    }
}

struct Writer {
    text: String,
    hero: Player,
    mode: Mode,
    /// 다음에 만날 끝 지점의 순번.
    next_end: usize,
    next_name: usize,
}

macro_rules! put {
    ($writer:expr, $($arg:tt)*) => {
        writeln!($writer.text, $($arg)*).expect("문자열에는 언제나 쓸 수 있다")
    };
}

impl Writer {
    fn kernel(&mut self, spec: &KernelSpec, hero: usize, rival: usize) {
        let Group { size, hands, lanes } = spec.group;
        let street = spec.street;
        let [rank_room, card_room] = Group::lane_room(spec.held[rival]);
        let ends = street.routes.ends().len();
        let own_rows = street.rows(self.hero);
        let their_rows = street.rows(self.hero.opponent());

        put!(
            self,
            "__kernel __attribute__((reqd_work_group_size({size}, 1, 1)))"
        );
        put!(self, "void {}(", spec.name);
        put!(self, "    __global const uint4* restrict own_boards,");
        put!(self, "    __global const uint4* restrict their_boards,");
        put!(self, "    __global const uint* restrict versus,");
        put!(self, "    __global const uint* restrict own_slots,");
        put!(self, "    __global const uint* restrict their_slots,");
        put!(self, "    __global const uint* restrict their_places,");
        put!(self, "    __global const ushort* restrict their_cards,");
        put!(self, "    __global const uint4* restrict lines,");
        put!(self, "    __global const uint* restrict sites,");
        put!(self, "    __global const float* restrict stakes,");
        put!(self, "    __global const float* restrict their_reach,");
        put!(self, "    __global const float* restrict their_table,");
        put!(self, "    __global float* restrict values");
        if self.mode == Mode::Update {
            put!(self, "    , __global const float* restrict own_reach,");
            put!(self, "    __global float* restrict regrets,");
            put!(self, "    __global float* restrict sums,");
            put!(
                self,
                "    const float positive, const float negative, const float fade"
            );
        }
        put!(self, ") {{");
        put!(self, "    __local float ranks[{}];", lanes * rank_room);
        put!(self, "    __local float cards[{}];", lanes * card_room);
        put!(self, "    __local float heads[{}];", lanes * BLOCKS);
        put!(self, "    const uint me = get_local_id(0);");
        put!(self, "    const uint instance = get_group_id(0);");
        // 보드가 같은 줄기끼리 이웃하게 두면 보드마다의 표를 캐시에서 다시 읽는다.
        put!(self, "    const uint which = instance % {};", spec.lines);
        put!(self, "    const uint board = instance / {};", spec.lines);
        put!(self, "    const uint4 line = lines[which];");
        put!(self, "    const uint4 own = own_boards[board];");
        put!(self, "    const uint4 their = their_boards[board];");
        put!(
            self,
            "    const uint site = sites[which * {} + own.w];",
            spec.turns
        );
        put!(
            self,
            "    __global const float* stake = stakes + which * {ends};"
        );
        // 누적합의 자리 0..=their.y를 2의 거듭제곱 길이로 잘라 조각이 BLOCKS개를 넘지 않게 한다.
        let bits = 32 - BLOCKS.ilog2();
        put!(
            self,
            "    const uint shift = their.y < {BLOCKS} ? 0 : {bits} - clz(their.y);"
        );

        for m in 0..hands {
            let offset = m * size;
            put!(self, "    const uint j{m} = me + {offset};");
            put!(self, "    uint low{m} = 0, high{m} = 0;");
            for index in 0..street.routes.reach_count(self.hero.opponent()) {
                put!(self, "    float r{m}_{index} = 0.0f;");
            }
            put!(self, "    if (j{m} < their.y) {{");
            put!(
                self,
                "        const uint place = their_places[their.x + j{m}];"
            );
            put!(
                self,
                "        low{m} = place & 0xFFFF; high{m} = place >> 16;"
            );
            put!(
                self,
                "        r{m}_0 = their_reach[site * {} + their_slots[their.x + j{m}]];",
                spec.widths[rival]
            );
            put!(
                self,
                "        const uint at = line.y + their.x * {their_rows} + j{m};"
            );
            for choice in street.routes.choices(self.hero.opponent()) {
                self.split_reach(m, choice.from, choice.to.start, choice.rows.clone());
            }
            put!(self, "    }}");
        }

        // 내 콤보가 누적합에서 읽을 자리.
        for m in 0..hands {
            put!(
                self,
                "    uint2 all{m} = 0, first{m} = 0, second{m} = 0, last{m} = 0;"
            );
            put!(self, "    uint same{m} = 0;");
            put!(self, "    if (j{m} < own.y) {{");
            put!(
                self,
                "        __global const uint* row = versus + own.x * 5 + j{m};"
            );
            for (field, name) in ["all", "first", "second", "last"].iter().enumerate() {
                put!(self, "        const uint {name} = row[own.z * {field}];");
                put!(
                    self,
                    "        {name}{m} = (uint2)({name} & 0xFFFF, {name} >> 16);"
                );
            }
            put!(self, "        same{m} = row[own.z * 4];");
            put!(self, "    }}");
            for end in 0..ends {
                put!(self, "    float v{m}_{end} = 0.0f;");
            }
        }

        let batches: Vec<&[Lane]> = street.routes.lanes(self.hero).chunks(lanes).collect();
        for (index, batch) in batches.iter().enumerate() {
            if index > 0 {
                put!(self, "    barrier(CLK_LOCAL_MEM_FENCE);");
            }
            self.batch(batch, hands, size, rank_room, card_room);
        }

        for m in 0..hands {
            put!(self, "    if (j{m} < own.y) {{");
            self.next_end = 0;
            let mut reach = String::new();
            if self.mode == Mode::Update {
                put!(
                    self,
                    "        const float h = own_reach[site * {} + own_slots[own.x + j{m}]];",
                    spec.widths[hero]
                );
                put!(
                    self,
                    "        const uint at = line.x + own.x * {own_rows} + j{m};"
                );
                reach.push('h');
            }
            let root = self.climb(&street.root, &reach, m);
            put!(self, "        values[line.z + own.x + j{m}] = {root};");
            put!(self, "    }}");
        }
        put!(self, "}}");
    }

    /// 상대가 고르는 지점 하나에서 액션마다의 도달 확률을 구한다.
    fn split_reach(&mut self, m: usize, from: usize, to: usize, rows: std::ops::Range<usize>) {
        let actions = rows.len();
        put!(self, "        {{");
        for (action, row) in rows.enumerate() {
            put!(
                self,
                "            const float p{action} = fmax(their_table[at + their.z * {row}], 0.0f);"
            );
        }
        let sum: Vec<String> = (0..actions).map(|action| format!("p{action}")).collect();
        put!(self, "            const float sum = {};", sum.join(" + "));
        put!(self, "            const bool learned = sum > FLT_MIN;");
        put!(
            self,
            "            const float share = learned ? r{m}_{from} * native_recip(sum) : 0.0f;"
        );
        put!(
            self,
            "            const float even = learned ? 0.0f : r{m}_{from} * {:?}f;",
            1.0 / actions as f32
        );
        for action in 0..actions {
            put!(
                self,
                "            r{m}_{} = p{action} * share + even;",
                to + action
            );
        }
        put!(self, "        }}");
    }

    /// 줄 몇 개의 누적합을 만들고 그 줄의 종료 노드의 가치를 꺼낸다.
    fn batch(
        &mut self,
        batch: &[Lane],
        hands: usize,
        size: usize,
        rank_room: usize,
        card_room: usize,
    ) {
        for m in 0..hands {
            put!(self, "    if (j{m} < their.y) {{");
            for (lane, Lane { reach, .. }) in batch.iter().enumerate() {
                let (ranks, cards) = (lane * rank_room, lane * card_room);
                put!(self, "        ranks[{ranks} + 1 + j{m}] = r{m}_{reach};");
                put!(self, "        cards[{cards} + low{m}] = r{m}_{reach};");
                put!(self, "        cards[{cards} + high{m}] = r{m}_{reach};");
            }
            put!(self, "    }}");
        }
        put!(self, "    barrier(CLK_LOCAL_MEM_FENCE);");
        // 핸드 랭크 순의 누적합은 조각마다, 카드마다의 누적합은 카드마다 작업 하나가 맡는다.
        let lanes = batch.len();
        put!(
            self,
            "    for (uint task = me; task < {}; task += {size}) {{",
            lanes * (BLOCKS + 52)
        );
        put!(self, "        __local float* row;");
        put!(self, "        uint i, end;");
        put!(self, "        if (task < {}) {{", lanes * BLOCKS);
        put!(
            self,
            "            row = ranks + task / {BLOCKS} * {rank_room};"
        );
        put!(self, "            i = (task % {BLOCKS}) << shift;");
        put!(
            self,
            "            end = min(i + (1u << shift), their.y + 1);"
        );
        put!(self, "            if (i == 0) row[0] = 0.0f;");
        put!(self, "        }} else {{");
        put!(
            self,
            "            const uint card = (task - {}) % 52;",
            lanes * BLOCKS
        );
        put!(
            self,
            "            row = cards + (task - {}) / 52 * {card_room};",
            lanes * BLOCKS
        );
        put!(self, "            i = their_cards[board * 64 + card];");
        put!(
            self,
            "            end = their_cards[board * 64 + card + 1];"
        );
        put!(self, "            row[i] = 0.0f;");
        put!(self, "        }}");
        put!(self, "        float sum = 0.0f;");
        put!(self, "        for (; i < end; ++i) {{");
        put!(self, "            sum += row[i];");
        put!(self, "            row[i] = sum;");
        put!(self, "        }}");
        put!(
            self,
            "        if (task < {}) heads[task] = sum;",
            lanes * BLOCKS
        );
        put!(self, "    }}");
        put!(self, "    barrier(CLK_LOCAL_MEM_FENCE);");
        // 조각마다, 그 앞에 있는 조각들의 합.
        put!(self, "    if (me < {lanes}) {{");
        put!(self, "        __local float* head = heads + me * {BLOCKS};");
        put!(self, "        const uint blocks = (their.y >> shift) + 1;");
        put!(self, "        float sum = 0.0f;");
        put!(self, "        for (uint i = 0; i < blocks; ++i) {{");
        put!(self, "            const float own_sum = head[i];");
        put!(self, "            head[i] = sum;");
        put!(self, "            sum += own_sum;");
        put!(self, "        }}");
        put!(self, "    }}");
        put!(self, "    barrier(CLK_LOCAL_MEM_FENCE);");

        for m in 0..hands {
            put!(self, "    if (j{m} < own.y) {{");
            for (lane, terminal) in batch.iter().enumerate() {
                put!(self, "        {{");
                let (ranks, cards) = (lane * rank_room, lane * card_room);
                put!(
                    self,
                    "            __local const float* rank = ranks + {ranks};"
                );
                put!(
                    self,
                    "            __local const float* card = cards + {cards};"
                );
                put!(
                    self,
                    "            __local const float* head = heads + {};",
                    lane * BLOCKS
                );
                put!(self, "            const float all = {};", ranked("their.y"));
                put!(
                    self,
                    "            const float a = card[last{m}.x], b = card[last{m}.y];"
                );
                if let Some((end, _)) = terminal.showdown {
                    put!(
                        self,
                        "            const float wins = {} - card[first{m}.x] - card[second{m}.x];",
                        ranked(&format!("all{m}.x"))
                    );
                    put!(
                        self,
                        "            const float losses = (all - {}) - (a - card[first{m}.y]) - \
                         (b - card[second{m}.y]);",
                        ranked(&format!("all{m}.y"))
                    );
                    put!(
                        self,
                        "            v{m}_{end} = stake[{end}] * (wins - losses);"
                    );
                }
                if let Some((end, _)) = terminal.fixed {
                    // 상대의 같은 콤보는 두 카드 모두에서 빠졌으므로 한 번 되돌린다.
                    put!(
                        self,
                        "            const float both = same{m} ? card[same{m}] - \
                         card[same{m} - 1] : 0.0f;"
                    );
                    put!(
                        self,
                        "            v{m}_{end} = stake[{end}] * (all - a - b + both);"
                    );
                }
                put!(self, "        }}");
            }
            put!(self, "    }}");
        }
    }

    /// `node`에서 내 콤보의 가치를 구하는 코드를 쓰고, 그 값을 담은 식을 돌려준다.
    fn climb(&mut self, node: &Node, reach: &str, m: usize) -> String {
        let decision = match node {
            Node::Decision(decision) => decision,
            Node::Terminal(_) => {
                let end = self.next_end;
                self.next_end += 1;
                return format!("v{m}_{end}");
            }
            Node::Chance(_) => unreachable!("리버 다음에는 카드가 깔리지 않는다"),
        };
        if let [only] = decision.children.as_slice() {
            return self.climb(only, reach, m);
        }
        let id = self.next_name;
        self.next_name += 1;
        if decision.player != self.hero {
            // 상대의 빈도는 종료 노드의 가치에 이미 들어 있다.
            let children: Vec<String> = decision
                .children
                .iter()
                .map(|child| self.climb(child, reach, m))
                .collect();
            put!(
                self,
                "        const float n{id} = {};",
                children.join(" + ")
            );
        } else if self.mode == Mode::BestResponse {
            let children = decision.children.iter();
            let best = children
                .map(|child| self.climb(child, reach, m))
                .reduce(|best, value| format!("fmax({best}, {value})"))
                .expect("행동이 있다");
            put!(self, "        const float n{id} = {best};");
        } else {
            self.learn(decision, reach, id, m);
        }
        format!("n{id}")
    }

    /// 내가 행동하는 노드의 가치를 구하고 누적값을 갱신한다.
    fn learn(&mut self, decision: &Decision, reach: &str, id: usize, m: usize) {
        let actions = decision.actions.len();
        for (action, row) in decision.rows.clone().enumerate() {
            put!(
                self,
                "        const float q{id}_{action} = regrets[at + own.z * {row}];"
            );
            put!(
                self,
                "        const float p{id}_{action} = fmax(q{id}_{action}, 0.0f);"
            );
        }
        let sum: Vec<String> = (0..actions).map(|a| format!("p{id}_{a}")).collect();
        put!(self, "        const float s{id} = {};", sum.join(" + "));
        put!(
            self,
            "        const float g{id} = s{id} > FLT_MIN ? native_recip(s{id}) : 0.0f;"
        );
        put!(
            self,
            "        const float e{id} = s{id} > FLT_MIN ? 0.0f : {:?}f;",
            1.0 / actions as f32
        );
        let mut values = Vec::new();
        for ((action, row), child) in decision.rows.clone().enumerate().zip(&decision.children) {
            put!(
                self,
                "        const float f{id}_{action} = p{id}_{action} * g{id} + e{id};"
            );
            put!(
                self,
                "        const float h{id}_{action} = {reach} * f{id}_{action};"
            );
            put!(
                self,
                "        sums[at + own.z * {row}] = mad(sums[at + own.z * {row}], fade, \
                 h{id}_{action});"
            );
            values.push(self.climb(child, &format!("h{id}_{action}"), m));
        }
        let node: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(action, value)| format!("f{id}_{action} * {value}"))
            .collect();
        put!(self, "        const float n{id} = {};", node.join(" + "));
        for ((action, row), value) in decision.rows.clone().enumerate().zip(&values) {
            put!(
                self,
                "        regrets[at + own.z * {row}] = mad(q{id}_{action}, \
                 q{id}_{action} > 0.0f ? positive : negative, {value} - n{id});"
            );
        }
    }
}

/// 핸드 랭크 순의 누적합에서 `at`번째 자리의 값을 읽는 식.
fn ranked(at: &str) -> String {
    format!("(rank[{at}] + head[{at} >> shift])")
}

/// 리버 카드마다의 가치를 턴 끝 지점마다 합하는 커널. `width`는 칸 순서인 배열의 길이이고 `cards`는
/// 깔릴 수 있는 리버 카드의 수다.
pub(crate) fn sum_source(name: &str, width: usize, cards: usize) -> String {
    format!(
        "__kernel void {name}(
    __global const float* restrict values,
    __global const uint4* restrict boards,
    __global const ushort* restrict places,
    __global const ushort* restrict mirrors,
    __global const uint2* restrict deals,
    __global const uint2* restrict sites,
    __global float* restrict totals
) {{
    const uint slot = get_global_id(0);
    const uint site = get_global_id(1);
    const uint2 at = sites[site];
    float total = 0.0f;
    for (uint card = 0; card < {cards}; ++card) {{
        const uint2 deal = deals[at.x * {cards} + card];
        const uint moved = mirrors[deal.y * {width} + slot];
        const uint place = places[deal.x * {width} + moved];
        if (place != 0xFFFF) {{
            total += values[at.y + boards[deal.x].x + place];
        }}
    }}
    totals[site * {width} + slot] = total;
}}
"
    )
}

/// 트리의 모양을 적은 문자열. 같으면 같은 커널을 쓸 수 있다. 금액은 빼고 적는다.
pub(crate) fn signature(node: &Node) -> String {
    match node {
        Node::Decision(decision) => {
            let children: Vec<String> = decision.children.iter().map(signature).collect();
            format!("{}[{}]", decision.player, children.join(","))
        }
        Node::Terminal(terminal) => match terminal {
            crate::tree::Terminal::Fold { folder, .. } => format!("{folder}-"),
            crate::tree::Terminal::Showdown { .. } => "=".to_string(),
        },
        Node::Chance(_) => unreachable!("리버 다음에는 카드가 깔리지 않는다"),
    }
}
