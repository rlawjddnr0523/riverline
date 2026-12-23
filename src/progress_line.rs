//! 풀이 진행 상황을 표준 오류에 보여 준다.
//!
//! 터미널이면 맨 아래 줄을 계속 고쳐 써서 지금 하는 일을 보여 주고, 아니면 exploitability를
//! 계산할 때마다 한 줄씩만 남긴다. 옛 Windows 콘솔에서도 깨지지 않게 ANSI 코드는 쓰지 않고
//! `\r`과 ASCII 문자만 쓴다.

use std::io::{IsTerminal, Write};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gto_solver::{Action, Card, Combo, FirstChoice, Player, Progress};

/// 상태 줄을 다시 그리는 간격.
const FRAME: Duration = Duration::from_millis(150);
/// 상태 줄을 지울 때 덮어쓰는 칸 수. 좁은 터미널에서 줄이 넘어가지 않는 폭이다.
const WIDTH: usize = 78;
const BAR: usize = 20;

pub(crate) struct Display {
    state: Arc<Mutex<State>>,
    /// 터미널에서 상태 줄을 그리는 스레드.
    painter: Option<JoinHandle<()>>,
    board: Vec<Card>,
}

struct State {
    started: Instant,
    target: f64,
    iterations: u32,
    /// 처음과 마지막으로 계산한 exploitability.
    first: Option<f64>,
    latest: Option<f64>,
    done: bool,
}

impl Display {
    pub(crate) fn start(target: f64, board: &[Card]) -> Display {
        let state = Arc::new(Mutex::new(State {
            started: Instant::now(),
            target,
            iterations: 0,
            first: None,
            latest: None,
            done: false,
        }));
        let painter = std::io::stderr().is_terminal().then(|| {
            let state = Arc::clone(&state);
            thread::spawn(move || paint(&state))
        });
        Display {
            state,
            painter,
            board: board.to_vec(),
        }
    }

    pub(crate) fn show(&mut self, event: Progress) {
        let mut state = self.state.lock().expect("진행 표시 잠금");
        match event {
            Progress::Iterated { iterations } => state.iterations = iterations,
            Progress::Checked {
                iterations,
                exploitability,
                first_choice,
            } => {
                state.first.get_or_insert(exploitability);
                state.latest = Some(exploitability);
                let mut line = format!(
                    "반복 {iterations}: exploitability {:.4}% (시작 팟 대비)",
                    exploitability * 100.0
                );
                if self.painter.is_some() {
                    line = format!("{line}  {}", clock(state.started.elapsed()));
                    // 상태 줄이 있던 자리를 지우고 그 자리에 남긴다.
                    let _ = write!(std::io::stderr(), "\r{:WIDTH$}\r", "");
                }
                // 진행 상황은 참고용이라 표준 오류가 닫혀 있어도 풀이를 계속한다.
                let _ = writeln!(std::io::stderr(), "{line}");
                if self.painter.is_some() {
                    for line in strategy_lines(first_choice, &self.board) {
                        let _ = writeln!(std::io::stderr(), "{line}");
                    }
                }
            }
        }
    }

    /// 상태 줄을 지우고 그리기를 멈춘다.
    pub(crate) fn finish(self) {
        self.state.lock().expect("진행 표시 잠금").done = true;
        if let Some(painter) = self.painter {
            let _ = painter.join();
        }
    }
}

fn paint(state: &Mutex<State>) {
    for frame in 0.. {
        {
            // 잠금을 쥔 채로 써야 기록 줄과 섞이지 않는다.
            let state = state.lock().expect("진행 표시 잠금");
            let mut stderr = std::io::stderr();
            if state.done {
                let _ = write!(stderr, "\r{:WIDTH$}\r", "");
                return;
            }
            let _ = write!(stderr, "\r{}", status(&state, frame));
            let _ = stderr.flush();
        }
        thread::sleep(FRAME);
    }
}

/// 지금 하는 일을 한 줄로 나타낸다.
fn status(state: &State, frame: usize) -> String {
    let spinner = ['|', '/', '-', '\\'][frame % 4];
    let elapsed = clock(state.started.elapsed());
    let Some((first, latest)) = state.first.zip(state.latest) else {
        let doing = if state.iterations == 0 {
            "트리를 만들고 첫 반복 중".to_string()
        } else {
            format!("반복 {}회 완료", state.iterations)
        };
        return format!("{spinner} {doing} | 경과 {elapsed}   ");
    };
    // exploitability는 빠르게 줄다가 느려지므로, 막대는 자릿수(로그)로 채운다.
    let done = (first / latest).ln() / (first / state.target).ln();
    let filled = (done.clamp(0.0, 1.0) * BAR as f64) as usize;
    format!(
        "{spinner} [{:<BAR$}] 반복 {} | {:.2}% -> {:.2}% | {elapsed}   ",
        "#".repeat(filled),
        state.iterations,
        latest * 100.0,
        state.target * 100.0,
    )
}

fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// 첫 선택의 전체 빈도와, 변화를 따라가 볼 대표 콤보 몇 개의 빈도.
fn strategy_lines(choice: &FirstChoice, board: &[Card]) -> Vec<String> {
    let row = |name: String, frequencies: &[f32]| {
        let cells: String = choice
            .actions
            .iter()
            .zip(frequencies)
            .map(|(&action, frequency)| format!("  {} {:>3.0}%", label(action), frequency * 100.0))
            .collect();
        format!("   {name}{cells}")
    };
    let player = match choice.player {
        Player::Oop => "OOP",
        Player::Ip => "IP ",
    };
    let mut lines = vec![row(format!("{player} 전체  "), &choice.average_frequencies)];
    for (name, combo) in samples(choice, board) {
        if let Some((_, frequencies)) = choice.combos.iter().find(|(c, _)| *c == combo) {
            lines.push(row(format!("{combo} {name}"), frequencies));
        }
    }
    lines
}

/// 레인지에서 고른 대표 콤보. 해당하는 콤보가 없는 종류는 뺀다. 이름은 화면 칸을 맞추려고
/// 폭을 6칸으로 채워 둔다. 한글은 한 글자가 두 칸이다.
fn samples(choice: &FirstChoice, board: &[Card]) -> Vec<(&'static str, Combo)> {
    const RANKS: &str = "23456789TJQKA";
    let strength = |card: Card| {
        let text = card.to_string();
        RANKS.find(&text[..1]).expect("카드 표기는 랭크로 시작한다")
    };
    let board: Vec<usize> = board.iter().map(|&card| strength(card)).collect();
    let top = board.iter().copied().max().unwrap_or(0);
    let ace = RANKS.len() - 1;
    let ranks = |combo: Combo| combo.cards().map(strength);
    let find = |wanted: &dyn Fn([usize; 2]) -> bool| {
        choice
            .combos
            .iter()
            .map(|&(combo, _)| combo)
            .filter(|&combo| wanted(ranks(combo)))
            .min_by_key(|&combo| ranks(combo).iter().sum::<usize>())
    };
    let samples = [
        ("셋    ", find(&|[a, b]| a == b && a == top)),
        ("에이스", find(&|[a, b]| a == ace && b == ace && top != ace)),
        (
            "탑페어",
            find(&|[a, b]| (a == top && !board.contains(&b)) || (b == top && !board.contains(&a))),
        ),
        (
            "짝없음",
            find(&|[a, b]| a != b && !board.contains(&a) && !board.contains(&b)),
        ),
    ];
    samples
        .into_iter()
        .filter_map(|(name, combo)| Some((name, combo?)))
        .collect()
}

fn label(action: Action) -> String {
    match action {
        Action::Check => "체크".to_string(),
        Action::Fold => "폴드".to_string(),
        Action::Call => "콜".to_string(),
        Action::AllIn => "올인".to_string(),
        Action::Bet(_) => action.to_string().replace("bet", "벳"),
        Action::Raise(_) => action.to_string().replace("raise", "레이즈"),
    }
}
