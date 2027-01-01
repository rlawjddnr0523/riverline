//! riverline 앱의 시제품. 실행하면 이 컴퓨터에서만 열리는 주소를 알려 준다.
//!
//! `cargo run --release -- [--port 8317] [--memory-gb 8] [--data 폴더] [--pack 파일.html]`

mod api;
mod charts;
mod http;
mod library;
mod practice;
mod preflop;
mod records;
mod workbench;

use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;

/// Windows 기본 할당자로는 풀이가 몇 배 느려진다.
#[cfg(windows)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

struct Options {
    port: u16,
    memory_gb: f64,
    /// 앱의 파일을 두는 폴더. `library`에 푼 판, `preflop`에 엔진이 낸 프리플랍 결과, `charts`에 여러 명이 앉은
    /// 테이블의 표(그 안의 `all-in`에는 계산기가 쓰는 손익), `records.jsonl`에 연습 기록이 있다.
    data: PathBuf,
    /// 켜는 대신, 여러 명 연습 화면을 표와 함께 이 파일 하나로 묶는다. 이 컴퓨터가 아닌 곳에서도 열 수 있다.
    pack: Option<PathBuf>,
}

fn options(mut args: impl Iterator<Item = String>) -> Option<Options> {
    let mut options = Options {
        port: 8317,
        memory_gb: 8.0,
        data: data_folder(),
        pack: None,
    };
    while let Some(name) = args.next() {
        let value = args.next()?;
        match name.as_str() {
            "--port" => options.port = value.parse().ok()?,
            "--memory-gb" => {
                options.memory_gb = value.parse().ok().filter(|&gb: &f64| gb > 0.0)?;
            }
            "--data" => options.data = value.into(),
            "--pack" => options.pack = Some(value.into()),
            _ => return None,
        }
    }
    Some(options)
}

/// 운영체제가 앱의 파일을 두라고 정한 곳. 알 수 없으면 지금 폴더 아래다.
fn data_folder() -> PathBuf {
    let (variable, inside) = if cfg!(windows) {
        ("APPDATA", "")
    } else if cfg!(target_os = "macos") {
        ("HOME", "Library/Application Support")
    } else {
        ("HOME", ".local/share")
    };
    let base = std::env::var_os(variable).map(PathBuf::from);
    base.unwrap_or_default().join(inside).join("riverline")
}

fn main() -> ExitCode {
    let Some(options) = options(std::env::args().skip(1)) else {
        eprintln!(
            "사용법: solve-app [--port 8317] [--memory-gb 8] [--data 폴더] [--pack 파일.html]"
        );
        return ExitCode::from(2);
    };
    let (charts, mut problems) = charts::Charts::read(&options.data.join("charts"));
    if let Some(file) = options.pack {
        for problem in &problems {
            eprintln!("표를 읽지 못해 넣지 않습니다: {problem}");
        }
        return match std::fs::write(&file, charts.page()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{}에 쓰지 못했습니다: {error}", file.display());
                ExitCode::FAILURE
            }
        };
    }
    let memory_limit = (options.memory_gb * (1u64 << 30) as f64) as u64;
    let (tables, unread) = preflop::Tables::read(&options.data.join("preflop"));
    problems.extend(unread);
    for problem in problems {
        eprintln!("플랍 전 결과를 읽지 못해 쓰지 않습니다: {problem}");
    }
    let result = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port)).and_then(|listener| {
        println!("브라우저에서 http://{} 을 여세요", listener.local_addr()?);
        println!(
            "푼 판과 연습 기록은 {}에 저장합니다",
            options.data.display()
        );
        let library = library::Library::new(options.data.join("library"));
        let records = records::Records::new(options.data.join("records.jsonl"));
        http::serve(
            listener,
            api::Api::new(memory_limit, library, tables, charts, records),
        )
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}번 포트를 열지 못했습니다: {error}", options.port);
            ExitCode::FAILURE
        }
    }
}
