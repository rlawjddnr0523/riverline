//! 세 명의 올인 승률표를 계산해 파일로 쓴다. 19MB라 저장소에는 넣지 않는다. M3 Pro의 저전력 코어 여섯 개로
//! 11분 걸렸다(2026-12-25).
//! `cargo run --release --example three_way_table -- <파일>`
//!
//! 파일 뒤에 스레드 수를 줄 수 있다. 없으면 코어 수만큼 쓴다. 결과는 스레드 수와 무관하다.

use std::time::Instant;

use gto_solver::ThreeWayEquities;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("쓸 파일의 이름을 주십시오")?;
    let threads = match args.next() {
        Some(text) => text.parse()?,
        None => 0,
    };
    let start = Instant::now();
    let table = ThreeWayEquities::compute(threads).to_bytes();
    std::fs::write(&path, &table)?;
    println!(
        "{path}에 {}바이트를 썼습니다. 계산 시간 {:.1}초",
        table.len(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
