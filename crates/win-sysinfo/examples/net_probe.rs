//! Standalone ETW per-process network capture probe (used for elevated vs
//! standard-token verification on remote test machines).
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn main() {
    let sampler = win_sysinfo::NetworkSampler::start();
    let ready = sampler.wait_ready(Duration::from_secs(5));
    println!(
        "READY={ready} AVAILABLE={} UNAVAILABLE={}",
        sampler.is_available(),
        sampler.is_unavailable()
    );
    let pid = std::process::id();
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut http_bytes: u64 = 0;
    while Instant::now() < deadline {
        if let Ok(mut stream) = TcpStream::connect("example.com:80") {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
            let req = b"GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(req);
            let mut buf = [0u8; 8192];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => http_bytes += n as u64,
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let snap = sampler.snapshot();
    println!(
        "SNAP_AVAILABLE={} TOTAL_PIDS={} SELF_PID={} SELF_ETW_BYTES={:?} HTTP_READ_BYTES={}",
        snap.available,
        snap.bytes_by_pid.len(),
        pid,
        snap.bytes_by_pid.get(&pid),
        http_bytes
    );
}
