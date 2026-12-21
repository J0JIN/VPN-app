//! 확인 서버로 송신 IP를 본다. 표준 라이브러리만 쓰므로 Linux와 Windows가 같이 쓴다.

use crate::config::Exit;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;

/// 확인 서버가 본문으로 돌려주는 출발지 IP. 터널이 기본 경로이므로 터널 안으로 나간다.
/// 연결과 읽기에 각각 timeout까지 쓴다. 응답이 조금씩 오면 읽기 호출마다 다시 기다리므로 합계가 조금 넘을 수 있다.
pub fn egress_ip(exit: &Exit, timeout: Duration) -> Result<Ipv4Addr, String> {
    egress_ip_at(exit.egress_check, timeout)
}

/// 확인 서버(check)가 본 이 기기의 출발지 IP. 경로는 라우팅이 정한다.
pub fn egress_ip_at(check: SocketAddrV4, timeout: Duration) -> Result<Ipv4Addr, String> {
    let mut stream = TcpStream::connect_timeout(&check.into(), timeout)
        .map_err(|error| format!("확인 서버 연결 실패: {error}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|error| format!("확인 서버 시간 제한 설정 실패: {error}"))?;
    let request = format!("GET / HTTP/1.0\r\nHost: {}\r\n\r\n", check.ip());
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("확인 서버 요청 실패: {error}"))?;
    let mut response = Vec::new();
    stream
        .take(4096)
        .read_to_end(&mut response)
        .map_err(|error| format!("확인 서버 응답 읽기 실패: {error}"))?;
    parse_egress_response(&String::from_utf8_lossy(&response))
}

fn parse_egress_response(response: &str) -> Result<Ipv4Addr, String> {
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or("확인 서버 응답 형식이 HTTP가 아님")?;
    if !head.starts_with("HTTP/1.0 200") && !head.starts_with("HTTP/1.1 200") {
        return Err(format!(
            "확인 서버 응답 코드가 200이 아님: {}",
            head.lines().next().unwrap_or("")
        ));
    }
    body.trim()
        .parse()
        .map_err(|_| "확인 서버 본문이 IPv4 주소가 아님".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_egress_response() {
        let ok = "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n203.0.113.10\n";
        assert_eq!(
            parse_egress_response(ok),
            Ok("203.0.113.10".parse().unwrap())
        );
        assert!(parse_egress_response("HTTP/1.0 404 Not Found\r\n\r\n203.0.113.10").is_err());
        assert!(parse_egress_response("HTTP/1.0 200 OK\r\n\r\n<html>").is_err());
        assert!(parse_egress_response("garbage").is_err());
    }
}
