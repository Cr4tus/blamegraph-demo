//! logstat reads a web access log and prints, for every endpoint, the number of requests, the
//! number of server errors and the 50th, 95th and 99th percentile of the latency.
//!
//! Line format: `<ip> <method> <path> <status> <bytes> <latency in microseconds>`.
//!
//! `logstat --bench` needs no input: it generates a deterministic synthetic log from a seeded
//! generator and analyses it in several rounds. This is the workload that blamegraph profiles.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::process::ExitCode;
use std::{env, fs};

/// Small deterministic generator (xorshift64*), so the benchmark is identical on every machine.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Endpoints with a typical latency in microseconds. `{}` is replaced by a random id.
const ENDPOINTS: [(&str, u64); 8] = [
    ("/", 400),
    ("/login", 1_500),
    ("/api/users/{}", 2_500),
    ("/api/orders/{}", 6_000),
    ("/api/orders/{}/items", 4_500),
    ("/search?q=rust", 12_000),
    ("/static/app.js", 300),
    ("/health", 120),
];

struct Entry<'a> {
    path: &'a str,
    status: u16,
    latency_us: u32,
}

#[derive(Default)]
struct Stats {
    requests: u64,
    errors: u64,
    latencies: Vec<u32>,
}

impl Stats {
    fn record(&mut self, status: u16, latency_us: u32) {
        self.requests += 1;
        if status >= 500 {
            self.errors += 1;
        }
        self.latencies.push(latency_us);
    }
}

struct Row {
    endpoint: String,
    requests: u64,
    errors: u64,
    p50: u32,
    p95: u32,
    p99: u32,
}

#[inline(never)]
fn generate_log(seed: u64, lines: usize) -> String {
    let mut rng = Rng::new(seed);
    let mut log = String::with_capacity(lines * 48);
    for _ in 0..lines {
        let (template, typical) = ENDPOINTS[rng.below(ENDPOINTS.len() as u64) as usize];
        let path = template.replace("{}", &rng.below(100_000).to_string());
        let method = if rng.below(10) == 0 { "POST" } else { "GET" };
        let status = match rng.below(100) {
            0..=1 => 500,
            2..=4 => 404,
            _ => 200,
        };
        let mut latency = typical + rng.below(typical);
        if rng.below(100) == 0 {
            latency *= 20; // slow tail
        }
        let _ = writeln!(
            log,
            "10.0.{}.{} {method} {path} {status} {} {latency}",
            rng.below(256),
            rng.below(256),
            rng.below(50_000),
        );
    }
    log
}

#[inline(never)]
fn parse_line(line: &str) -> Option<Entry<'_>> {
    let mut parts = line.split(' ');
    let _ip = parts.next()?;
    let _method = parts.next()?;
    let path = parts.next()?;
    let status = parts.next()?.parse().ok()?;
    let _bytes: u64 = parts.next()?.parse().ok()?;
    let latency_us = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Entry {
        path,
        status,
        latency_us,
    })
}

/// Drops the query string and replaces numeric path segments with `:id`.
#[inline(never)]
fn normalize_path(path: &str) -> String {
    let path = path.split('?').next().unwrap_or(path);
    let mut out = String::with_capacity(path.len());
    for segment in path.split('/').skip(1) {
        out.push('/');
        if !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()) {
            out.push_str(":id");
        } else {
            out.push_str(segment);
        }
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

#[inline(never)]
fn aggregate(log: &str) -> HashMap<String, Stats> {
    let mut by_endpoint: HashMap<String, Stats> = HashMap::new();
    for line in log.lines() {
        let Some(entry) = parse_line(line) else {
            continue; // malformed lines are skipped
        };
        let key = normalize_path(entry.path);
        by_endpoint
            .entry(key)
            .or_default()
            .record(entry.status, entry.latency_us);
    }
    by_endpoint
}

/// Nearest-rank percentile of an ascending slice. `p` is between 0 and 1.
#[inline(never)]
fn percentile(sorted: &[u32], p: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[inline(never)]
fn summarize(by_endpoint: HashMap<String, Stats>) -> Vec<Row> {
    let mut rows: Vec<Row> = by_endpoint
        .into_iter()
        .map(|(endpoint, mut stats)| {
            stats.latencies.sort_unstable();
            Row {
                endpoint,
                requests: stats.requests,
                errors: stats.errors,
                p50: percentile(&stats.latencies, 0.50),
                p95: percentile(&stats.latencies, 0.95),
                p99: percentile(&stats.latencies, 0.99),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then(a.endpoint.cmp(&b.endpoint))
    });
    rows
}

fn print_rows(rows: &[Row]) {
    println!(
        "{:<24} {:>9} {:>7} {:>8} {:>8} {:>8}",
        "endpoint", "requests", "errors", "p50 us", "p95 us", "p99 us"
    );
    for r in rows {
        println!(
            "{:<24} {:>9} {:>7} {:>8} {:>8} {:>8}",
            r.endpoint, r.requests, r.errors, r.p50, r.p95, r.p99
        );
    }
}

/// Folds the rows into one number, so that a change in the output is easy to notice.
fn checksum(rows: &[Row]) -> u64 {
    rows.iter().fold(0u64, |acc, r| {
        acc.rotate_left(7) ^ r.requests ^ (u64::from(r.p50) << 20) ^ (u64::from(r.p99) << 40)
    })
}

fn bench(rounds: u64, lines: usize) {
    let mut total = 0;
    let mut last = Vec::new();
    for round in 0..rounds {
        let log = generate_log(0x5eed + round, lines);
        let rows = summarize(aggregate(&log));
        total ^= checksum(&rows);
        last = rows;
    }
    print_rows(&last);
    println!("rounds: {rounds}, lines per round: {lines}, checksum: {total:016x}");
}

fn usage() -> ExitCode {
    eprintln!("usage: logstat --bench [--rounds N] [--lines N]\n       logstat FILE");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--bench") => {
            let mut rounds = 24;
            let mut lines = 150_000;
            let mut rest = args[1..].iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().and_then(|v| v.parse::<u64>().ok());
                match (flag.as_str(), value) {
                    ("--rounds", Some(v)) => rounds = v,
                    ("--lines", Some(v)) => lines = v as usize,
                    _ => return usage(),
                }
            }
            bench(rounds, lines);
            ExitCode::SUCCESS
        }
        Some(path) if !path.starts_with('-') => match fs::read_to_string(path) {
            Ok(log) => {
                print_rows(&summarize(aggregate(&log)));
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("logstat: {path}: {err}");
                ExitCode::from(1)
            }
        },
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_valid_line() {
        let e = parse_line("10.0.1.2 GET /api/users/7 200 512 1834").unwrap();
        assert_eq!(
            (e.path, e.status, e.latency_us),
            ("/api/users/7", 200, 1834)
        );
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(parse_line("").is_none());
        assert!(parse_line("10.0.1.2 GET /x 200 512").is_none());
        assert!(parse_line("10.0.1.2 GET /x ok 512 10").is_none());
        assert!(parse_line("10.0.1.2 GET /x 200 512 10 extra").is_none());
    }

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(
            normalize_path("/api/orders/123/items"),
            "/api/orders/:id/items"
        );
        assert_eq!(normalize_path("/search?q=rust"), "/search");
    }

    #[test]
    fn percentile_uses_nearest_rank() {
        let v: Vec<u32> = (1..=100).collect();
        assert_eq!(percentile(&v, 0.50), 50);
        assert_eq!(percentile(&v, 0.99), 99);
        assert_eq!(percentile(&v, 1.0), 100);
        assert_eq!(percentile(&[], 0.5), 0);
    }

    #[test]
    fn log_is_deterministic_and_fully_parsable() {
        let a = generate_log(1, 500);
        assert_eq!(a, generate_log(1, 500));
        assert_ne!(a, generate_log(2, 500));
        assert!(a.lines().all(|l| parse_line(l).is_some()));
    }

    #[test]
    fn counts_requests_and_errors() {
        let log = "1.1.1.1 GET /a/1 200 1 100\n1.1.1.1 GET /a/2 500 1 300\nbroken\n";
        let rows = summarize(aggregate(log));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].endpoint, "/a/:id");
        assert_eq!((rows[0].requests, rows[0].errors), (2, 1));
        assert_eq!((rows[0].p50, rows[0].p99), (100, 300));
    }
}
