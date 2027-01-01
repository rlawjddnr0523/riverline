//! 이 컴퓨터의 브라우저만 상대하는 아주 작은 HTTP 서버.
//!
//! 앱이 되면 없어질 부분이라 필요한 것만 있다. 요청 하나에 연결 하나를 쓰고 닫는다.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use crate::api::{Api, Reply};

/// 요청 줄과 머리글을 합한 크기의 한도.
const HEAD_LIMIT: u64 = 16 << 10;
const BODY_LIMIT: usize = 1 << 20;
const PATIENCE: Duration = Duration::from_secs(10);

const PAGES: [(&str, &str, &str); 11] = [
    (
        "/",
        "text/html; charset=utf-8",
        include_str!("../web/index.html"),
    ),
    (
        "/table",
        "text/html; charset=utf-8",
        include_str!("../web/table.html"),
    ),
    (
        "/table.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/table.js"),
    ),
    (
        "/calc.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/calc.js"),
    ),
    (
        "/seats.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/seats.js"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/app.js"),
    ),
    (
        "/common.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/common.js"),
    ),
    (
        "/practice.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/practice.js"),
    ),
    (
        "/preflop.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/preflop.js"),
    ),
    (
        "/records.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/records.js"),
    ),
    (
        "/style.css",
        "text/css; charset=utf-8",
        include_str!("../web/style.css"),
    ),
];

/// `listener`로 오는 요청에 끝없이 답한다.
pub fn serve(listener: TcpListener, api: Api) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    let api = Arc::new(api);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let api = Arc::clone(&api);
        std::thread::spawn(move || {
            // 브라우저가 먼저 끊은 것이라 할 일이 없다.
            let _ = answer(stream, port, &api);
        });
    }
    Ok(())
}

fn answer(mut stream: TcpStream, port: u16, api: &Api) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let request = read_request(&mut BufReader::new(&stream))?;
    let (status, kind, body) = match request {
        Err(status) => (status, "text/plain; charset=utf-8", Vec::new()),
        Ok(request) => respond(&request, port, api),
    };
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\n\
         Connection: close\r\n\r\n",
        if status == 200 { "OK" } else { "Error" },
        body.len()
    )?;
    stream.write_all(&body)?;
    stream.flush()
}

#[derive(Debug, PartialEq, Default)]
struct Request {
    method: String,
    path: String,
    query: String,
    host: String,
    origin: Option<String>,
    is_json: bool,
    body: Vec<u8>,
}

/// 요청 하나를 읽는다. 잘못된 요청이면 안쪽 오류에 HTTP 상태 번호가 있다.
fn read_request(stream: &mut impl BufRead) -> io::Result<Result<Request, u16>> {
    let mut head = stream.by_ref().take(HEAD_LIMIT);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(Err(400));
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut request = Request {
        method: method.into(),
        path: path.into(),
        query: query.into(),
        ..Request::default()
    };
    let mut length = 0;
    loop {
        let mut line = String::new();
        if head.read_line(&mut line)? == 0 {
            return Ok(Err(400));
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Ok(Err(400));
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => request.host = value.into(),
            "origin" => request.origin = Some(value.into()),
            "content-type" => {
                request.is_json =
                    value.split(';').next().map(str::trim) == Some("application/json");
            }
            "content-length" => match value.parse() {
                Ok(value) => length = value,
                Err(_) => return Ok(Err(400)),
            },
            "transfer-encoding" => return Ok(Err(400)),
            _ => {}
        }
    }
    if length > BODY_LIMIT {
        return Ok(Err(413));
    }
    request.body = vec![0; length];
    stream.read_exact(&mut request.body)?;
    Ok(Ok(request))
}

fn respond(request: &Request, port: u16, api: &Api) -> (u16, &'static str, Vec<u8>) {
    const JSON: &str = "application/json; charset=utf-8";
    let forbidden = (403, JSON, b"{\"error\":\"\"}".to_vec());
    // 다른 사이트가 사용자의 브라우저를 거쳐 이 서버를 부리지 못하게 한다. 이름을 이 컴퓨터로 돌린
    // 사이트는 Host가 다르고, 다른 사이트에서 보낸 것은 Origin이 다르다.
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !ours.contains(&request.host) {
        return forbidden;
    }
    if let Some(origin) = &request.origin
        && !ours.iter().any(|host| *origin == format!("http://{host}"))
    {
        return forbidden;
    }
    if let Some(path) = request.path.strip_prefix("/api/") {
        if request.method == "POST" && !request.is_json {
            return forbidden;
        }
        let Reply { status, body } =
            api.handle(&request.method, path, &request.query, &request.body);
        return (status, JSON, body.to_string().into_bytes());
    }
    let page = PAGES.iter().find(|(path, ..)| *path == request.path);
    match page {
        Some((_, kind, text)) if request.method == "GET" => (200, kind, text.as_bytes().to_vec()),
        _ => (404, "text/plain; charset=utf-8", Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Request, u16> {
        read_request(&mut text.as_bytes()).unwrap()
    }

    #[test]
    fn a_request_is_read_with_its_body() {
        let request = read(
            "POST /api/solve?a=b HTTP/1.1\r\nHost: localhost:1\r\nContent-Type: application/json; \
             charset=utf-8\r\ncontent-length: 2\r\n\r\n{}rest",
        )
        .unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(
            (request.path.as_str(), request.query.as_str()),
            ("/api/solve", "a=b")
        );
        assert_eq!(request.host, "localhost:1");
        assert!(request.is_json);
        assert_eq!(request.body, b"{}");
    }

    #[test]
    fn broken_and_oversized_requests_are_refused() {
        assert_eq!(read("\r\n"), Err(400));
        assert_eq!(read("GET / HTTP/1.1\r\nno colon\r\n\r\n"), Err(400));
        assert_eq!(
            read("GET / HTTP/1.1\r\nContent-Length: x\r\n\r\n"),
            Err(400)
        );
        assert_eq!(read("GET / HTTP/1.1\r\nHost: a\r\n"), Err(400));
        assert_eq!(
            read("POST / HTTP/1.1\r\nContent-Length: 1048577\r\n\r\n"),
            Err(413)
        );
        let endless = format!("GET / HTTP/1.1\r\nHost: {}", "a".repeat(20 << 10));
        assert_eq!(read(&endless), Err(400));
    }

    /// 두 화면이 부르는 파일은 모두 있고, 아무도 부르지 않는 파일은 없다.
    #[test]
    fn every_file_of_the_pages_is_served() {
        let pages = [
            include_str!("../web/index.html"),
            include_str!("../web/table.html"),
        ];
        let mut files: Vec<String> = ["src=\"", "rel=\"stylesheet\" href=\""]
            .iter()
            .flat_map(|mark| pages.iter().flat_map(move |page| page.split(mark).skip(1)))
            .map(|rest| format!("/{}", rest.split('"').next().unwrap()))
            .collect();
        files.extend(["/".into(), "/table".into()]);
        files.sort();
        files.dedup();
        let mut served: Vec<&str> = PAGES.iter().map(|(path, ..)| *path).collect();
        served.sort();
        assert_eq!(files, served);
    }

    #[test]
    fn only_this_computers_own_page_is_answered() {
        let library = crate::library::Library::new("없는 폴더".into());
        let tables = crate::preflop::Tables::default();
        let records = crate::records::Records::new("없는 폴더/records.jsonl".into());
        let api = Api::new(1 << 30, library, tables, Default::default(), records);
        let ask = |host: &str, origin: Option<&str>, method: &str, path: &str, is_json| {
            let request = Request {
                method: method.into(),
                path: path.into(),
                host: host.into(),
                origin: origin.map(Into::into),
                is_json,
                ..Request::default()
            };
            respond(&request, 8317, &api).0
        };
        assert_eq!(ask("localhost:8317", None, "GET", "/", false), 200);
        assert_eq!(
            ask("127.0.0.1:8317", None, "GET", "/api/status", false),
            200
        );
        assert_eq!(
            ask("evil.example:8317", None, "GET", "/api/status", false),
            403
        );
        let ours = Some("http://localhost:8317");
        assert_eq!(ask("localhost:8317", ours, "POST", "/api/stop", true), 400);
        assert_eq!(ask("localhost:8317", ours, "POST", "/api/stop", false), 403);
        let theirs = Some("https://evil.example");
        assert_eq!(
            ask("localhost:8317", theirs, "POST", "/api/stop", true),
            403
        );
        assert_eq!(
            ask("localhost:8317", None, "GET", "/../Cargo.toml", false),
            404
        );
        assert_eq!(ask("localhost:8317", None, "POST", "/", true), 404);
    }
}
