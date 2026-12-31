//! Tut für tools/update-probe.ps1 so, als wäre es GitHub: updateserver Port Ordner
use std::io::{BufRead, BufReader, Write};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let l = std::net::TcpListener::bind(format!("127.0.0.1:{}", a[1])).unwrap();
    for mut c in l.incoming().flatten() {
        let mut z = String::new();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let _ = r.read_line(&mut z);
        while r.read_line(&mut String::new()).is_ok_and(|n| n > 2) {}
        let weg = z.split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_string();
        println!("{weg}");
        let _ = match std::fs::read(std::path::Path::new(&a[2]).join(weg)) {
            Ok(b) => write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b)),
            Err(_) => write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
        };
    }
}
