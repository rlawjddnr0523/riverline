//! 핸드 클래스끼리의 올인 승률표를 다시 만들어 `data/all_in_equity.bin`에 쓴다.
//! `cargo run --release --example all_in_table`
//!
//! 인자로 스레드 수를 줄 수 있다. 없으면 코어 수만큼 쓴다. 결과는 스레드 수와 무관하다.

use std::time::Instant;

use gto_solver::compute_all_in_table;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let threads = match std::env::args().nth(1) {
        Some(text) => text.parse()?,
        None => 0,
    };
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/all_in_equity.bin");
    let start = Instant::now();
    let table = compute_all_in_table(threads);
    std::fs::write(path, &table)?;
    println!(
        "{path}에 {}바이트를 썼습니다. 계산 시간 {:.1}초",
        table.len(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
