//! Disposable, single-threaded checkout service and in-memory price store.
//! Both run in the same pod. The HTTP listener is only for the lab.
#![forbid(unsafe_code)]
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

const STORE: &str = "127.0.0.1:7000";

fn store() -> io::Result<()> {
    for client in TcpListener::bind(STORE)?.incoming() {
        let mut socket = client?;
        let mut key = [0; 3];
        while socket.read_exact(&mut key).is_ok() {
            if &key != b"sku" || socket.write_all(b"499").is_err() {
                break;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Ok,
    Timeout,
    Unavailable,
}

struct Checkout {
    tx: SyncSender<Option<TcpStream>>,
    rx: Receiver<Option<TcpStream>>,
    held: Option<TcpStream>,
    history: VecDeque<(Instant, Outcome)>,
}

fn price(socket: &mut TcpStream) -> io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    socket.write_all(b"sku")?;
    let mut value = [0; 3];
    socket.read_exact(&mut value)?;
    if &value != b"499" {
        return Err(io::Error::other("unexpected price"));
    }
    Ok(())
}

impl Checkout {
    fn request(&self) -> Outcome {
        let Ok(connection) = self.rx.recv_timeout(Duration::from_millis(50)) else {
            return Outcome::Timeout;
        };
        let mut connection = connection.or_else(|| TcpStream::connect(STORE).ok());
        let success = connection.as_mut().is_some_and(|s| price(s).is_ok());
        let _ = self.tx.send(if success { connection } else { None });
        if success {
            Outcome::Ok
        } else {
            Outcome::Unavailable
        }
    }

    fn metrics(&mut self) -> String {
        while self
            .history
            .front()
            .is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(10))
        {
            self.history.pop_front();
        }
        let used = if self.held.is_some() { 100 } else { 0 };
        let errors = self
            .history
            .iter()
            .filter(|(_, s)| *s != Outcome::Ok)
            .count();
        let timeouts = self
            .history
            .iter()
            .filter(|(_, s)| *s == Outcome::Timeout)
            .count();
        let mut text = format!(
            "incidentpilot_pool_used_percent {used}\nincidentpilot_pool_timeouts {timeouts}\n"
        );
        if !self.history.is_empty() {
            let rate = 100.0 * errors as f64 / self.history.len() as f64;
            text.push_str(&format!("incidentpilot_http_5xx_percent {rate}\n"));
        }
        text
    }

    fn handle(&mut self, mut stream: TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(&stream).take(8192);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
        }
        let (status, body) = match path.as_str() {
            "/metrics" => ("200 OK", self.metrics()),
            "/checkout" => {
                let outcome = self.request();
                self.history.push_back((Instant::now(), outcome));
                match outcome {
                    Outcome::Ok => ("200 OK", "499\n".into()),
                    Outcome::Timeout => ("503 Service Unavailable", "pool timeout\n".into()),
                    Outcome::Unavailable => (
                        "503 Service Unavailable",
                        "price store unavailable\n".into(),
                    ),
                }
            }
            _ => ("404 Not Found", String::new()),
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }
}

fn main() -> io::Result<()> {
    let fault = std::env::var("FAULT").unwrap_or_default();
    if std::env::args().nth(1).as_deref() == Some("store") {
        if fault == "crash" {
            return Err(io::Error::other("lab fault: price store startup failure"));
        }
        return store();
    }
    let (tx, rx) = sync_channel(1);
    let mut shop = Checkout {
        tx,
        rx,
        held: None,
        history: VecDeque::new(),
    };
    if fault == "pool" {
        for _ in 0..100 {
            if let Ok(stream) = TcpStream::connect(STORE) {
                shop.held = Some(stream);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if shop.held.is_none() {
            return Err(io::Error::other("price store not ready"));
        }
    } else {
        shop.tx.send(None).map_err(io::Error::other)?;
    }
    for stream in TcpListener::bind("127.0.0.1:8080")?.incoming() {
        if let Err(e) = shop.handle(stream?) {
            eprintln!("{e}");
        }
    }
    Ok(())
}
