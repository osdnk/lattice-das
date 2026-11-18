//! The run report: prover and verifier stages side by side, sizes, then the full-DAS throughput
//! with the upload, download and total time it is computed from; a prove- or verify-only run prints its side.

use std::fmt;
use std::time::{Duration, Instant};

use crate::config::{Config, SECURITY_BITS};
use crate::das::{bytes_per_second, full_das_seconds, full_das_throughput, MIB};
use crate::prover::ProverReport;
use crate::verifier::VerifierReport;

pub type Stages = Vec<(&'static str, Duration)>;

pub fn timed<T>(stages: &mut Stages, name: &'static str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let x = f();
    stages.push((name, t.elapsed()));
    x
}

pub struct Report<'a> {
    pub cfg: &'a Config,
    pub prover: ProverReport,
    pub verifier: VerifierReport,
}

pub struct Proved<'a> {
    pub cfg: &'a Config,
    pub prover: ProverReport,
    pub path: &'a str,
    pub file_bytes: usize,
}

pub struct Verified<'a> {
    pub cfg: &'a Config,
    pub verifier: VerifierReport,
    pub path: &'a str,
}

fn time(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1e3;
    if ms < 999.95 { format!("{ms:.1} ms") } else { format!("{:.2} s", ms / 1e3) }
}

fn secs(s: f64) -> String {
    time(Duration::from_secs_f64(s))
}

fn kb(b: u64) -> String {
    format!("{:.1} KB  ", b as f64 / 1024.0)
}

fn mib(b: u64) -> String {
    format!("{:.2} MiB", b as f64 / MIB)
}

fn rate(mib_s: f64) -> String {
    format!("{mib_s:.2} MiB/s")
}

enum Line {
    Cells(Vec<String>),
    Rule,
}

/// Column `i` is left-aligned iff `left[i]`, and followed by `│` iff `bar[i]`.
struct Grid {
    left: Vec<bool>,
    bar: Vec<bool>,
    lines: Vec<Line>,
}

impl Grid {
    fn render(&self) -> Vec<String> {
        let n = self.left.len();
        let cells = self.lines.iter().filter_map(|l| if let Line::Cells(c) = l { Some(c) } else { None });
        let w: Vec<usize> = (0..n).map(|i| cells.clone().map(|c| c[i].chars().count()).max().unwrap_or(0)).collect();
        let gap = |i: usize, bar: &'static str, plain: &'static str| if i + 1 == n { "" } else if self.bar[i] { bar } else { plain };
        let line = |l: &Line| match l {
            Line::Cells(c) => (0..n).fold(" ".to_string(), |s, i| {
                let cell = if self.left[i] { format!("{:<1$}", c[i], w[i]) } else { format!("{:>1$}", c[i], w[i]) };
                s + &cell + gap(i, " │ ", "  ")
            }) + " ",
            Line::Rule => (0..n).fold("─".to_string(), |s, i| s + &"─".repeat(w[i]) + gap(i, "─┼─", "──")) + "─",
        };
        self.lines.iter().map(line).collect()
    }
}

fn header(cfg: &Config, (h, w): (usize, usize)) -> Vec<String> {
    let mode = if cfg!(feature = "parallel") { "parallel" } else { "single-core" };
    let bytes = cfg.data_bits() / 8;
    vec![
        format!("ajtai-merkle · {} · {SECURITY_BITS}-bit · {mode}", cfg.name),
        format!(
            "data {} ({} KB): {} × {} → {} × {} over F_q → {h} × {w} ring elements",
            mib(bytes),
            bytes / 1024,
            cfg.rows,
            cfg.m(),
            cfg.rows,
            cfg.l()
        ),
    ]
}

/// Stage rows, then summary rows.
struct Side {
    head: &'static str,
    parts: [Vec<[String; 2]>; 2],
}

fn side(head: &'static str, stages: &Stages, total: Duration, setup: Duration) -> Side {
    let stages = stages.iter().map(|&(name, d)| [name.into(), time(d)]).collect();
    Side { head, parts: [stages, vec![["total".into(), time(total)], ["setup (offline)".into(), time(setup)]]] }
}

fn prover_side(p: &ProverReport) -> Side {
    let throughput = p.traffic.payload as f64 / MIB / p.total.as_secs_f64();
    let mut s = side("prover", &p.stages, p.total, p.setup);
    s.parts[1].push(["throughput (excl. bandwidth)".into(), rate(throughput)]);
    s
}

fn verifier_side(v: &VerifierReport) -> Side {
    side("verifier", &v.stages, v.total, v.setup)
}

fn stages(sides: &[Side]) -> Grid {
    let mut lines = vec![Line::Cells(sides.iter().flat_map(|s| [s.head.into(), "time".into()]).collect())];
    for part in 0..2 {
        let depth = sides.iter().map(|s| s.parts[part].len()).max().unwrap_or(0);
        lines.push(Line::Rule);
        lines.extend((0..depth).map(|i| {
            Line::Cells(sides.iter().flat_map(|s| s.parts[part].get(i).cloned().unwrap_or_default()).collect())
        }));
    }
    Grid { left: [true, false].repeat(sides.len()), bar: [false, true].repeat(sides.len()), lines }
}

fn sizes(cfg: &Config, p: &ProverReport) -> Grid {
    let t = &p.traffic;
    let row = |label: String, size: String| Line::Cells(vec![label, size]);
    let lines = vec![
        row("sizes".into(), String::new()),
        Line::Rule,
        row("package".into(), kb(p.package_bytes as u64)),
        row("  root".into(), kb(t.commit)),
        row(format!("  opening ({} paths)", cfg.required_paths()), kb(t.sample)),
        row("  proof".into(), kb(t.proof)),
        row("codeword".into(), mib(t.codeword)),
        row("dissemination paths (all columns)".into(), mib(t.paths)),
        Line::Rule,
        row("upload   = codeword + root + proof + all paths".into(), mib(t.upload())),
        row("download = root + proof + opening".into(), kb(t.download())),
    ];
    Grid { left: vec![true, false], bar: vec![false, false], lines }
}

fn das(cfg: &Config, p: &ProverReport, v: &VerifierReport) -> Vec<String> {
    let (t, p, v, up, down) = (&p.traffic, p.total, v.total, cfg.upload_mbps, cfg.download_mbps);
    let wire = |bytes: u64, mbps| secs(bytes as f64 / bytes_per_second(mbps));
    let head = ["B_up / B_down", "upload", "download", "T_total", "throughput"];
    let row = vec![
        format!("{up} / {down} Mbps"),
        wire(t.upload(), up),
        wire(t.download(), down),
        secs(full_das_seconds(t, p, v, up, down)),
        rate(full_das_throughput(t, p, v, up, down)),
    ];
    let lines = vec![Line::Cells(head.map(String::from).into()), Line::Rule, Line::Cells(row)];
    let grid = Grid { left: vec![false; 5], bar: vec![true, true, true, true, false], lines };
    let title = [
        format!("full DAS (LeanDA model, upload {up} Mbps, download {down} Mbps, all paths counted, setup excluded)"),
        "T_total = prover total + verifier total + upload / B_up + download / B_down".to_string(),
    ];
    [title.to_vec(), grid.render()].concat()
}

fn sections(f: &mut fmt::Formatter, sections: &[Vec<String>]) -> fmt::Result {
    write!(f, "{}", sections.iter().map(|s| s.join("\n")).collect::<Vec<_>>().join("\n\n"))
}

impl fmt::Display for Report<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (cfg, p, v) = (self.cfg, &self.prover, &self.verifier);
        let sides = [prover_side(p), verifier_side(v)];
        sections(f, &[header(cfg, p.ring), stages(&sides).render(), sizes(cfg, p).render(), das(cfg, p, v)])
    }
}

impl fmt::Display for Proved<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (cfg, p) = (self.cfg, &self.prover);
        let file = format!("wrote {}: {} B", self.path, self.file_bytes);
        sections(f, &[header(cfg, p.ring), stages(&[prover_side(p)]).render(), sizes(cfg, p).render(), vec![file]])
    }
}

impl fmt::Display for Verified<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (cfg, v) = (self.cfg, &self.verifier);
        let file = format!("read {}: package {} B", self.path, v.package_bytes);
        sections(f, &[header(cfg, v.ring), stages(&[verifier_side(v)]).render(), vec![file]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::das::Traffic;

    fn ms(x: f64) -> Duration {
        Duration::from_secs_f64(x / 1e3)
    }

    fn stages(named: &[(&'static str, f64)]) -> Stages {
        named.iter().map(|&(n, x)| (n, ms(x))).collect()
    }

    fn report(cfg: &Config, prover_stages: Stages, verifier_stages: Stages) -> Report<'_> {
        let traffic = Traffic { commit: 200, sample: 383_283, proof: 126_566, paths: 84_840_000, ..Traffic::new(cfg) };
        let prover = ProverReport {
            ring: (cfg.blocks(), cfg.l()),
            setup: ms(7868.0),
            total: ms(34_914.0),
            stages: prover_stages,
            package_bytes: 510_062,
            traffic,
        };
        let verifier = VerifierReport {
            ring: (cfg.blocks(), cfg.l()),
            setup: ms(35.0),
            total: ms(21.2),
            stages: verifier_stages,
            package_bytes: 510_062,
        };
        Report { cfg, prover, verifier }
    }

    fn check_alignment(out: &str) {
        let sections: Vec<&str> = out.split("\n\n").collect();
        assert_eq!(sections.len(), 4, "{out}");
        for section in &sections[1..] {
            let rows: Vec<usize> =
                section.lines().filter(|l| l.starts_with([' ', '─'])).map(|l| l.chars().count()).collect();
            assert!(rows.len() >= 3, "{section}");
            assert!(rows.iter().all(|&w| w == rows[0]), "ragged section:\n{section}");
        }
        assert!(out.lines().all(|l| l.chars().count() <= 100), "{out}");
    }

    #[test]
    fn the_table_is_aligned_and_carries_every_number() {
        let cfg = Config::data_50();
        let prover = stages(&[
            ("encode", 228.9),
            ("lift", 434.6),
            ("tree", 1258.3),
            ("open", 4.4),
            ("open all", 1522.4),
            ("commit", 3662.0),
            ("prove", 27_766.0),
            ("encode package", 1.7),
        ]);
        let verifier = stages(&[("decode", 2.9), ("verify paths", 7.1), ("verify proof", 11.1)]);
        let r = report(&cfg, prover, verifier);
        let out = r.to_string();
        check_alignment(&out);
        let (t, p, v) = (&r.prover.traffic, r.prover.total, r.verifier.total);
        let (up, down) = (cfg.upload_mbps, cfg.download_mbps);
        let das = [
            "upload 200 Mbps, download 50 Mbps".to_string(),
            "200 / 50 Mbps".to_string(),
            secs(t.upload() as f64 / bytes_per_second(up)),
            secs(t.download() as f64 / bytes_per_second(down)),
            secs(full_das_seconds(t, p, v, up, down)),
            rate(full_das_throughput(t, p, v, up, down)),
        ];
        let fixed = [
            "data_50", "128-bit", if cfg!(feature = "parallel") { "parallel" } else { "single-core" }, "51200 KB", "16384 × 512",
            "16384 × 1024", "1024 × 1024", "228.9 ms", "434.6 ms", "1.26 s", "4.4 ms", "1.52 s", "3.66 s", "27.77 s", "1.7 ms",
            "34.91 s", "7.87 s", "1.43 MiB/s", "2.9 ms", "7.1 ms", "11.1 ms", "21.2 ms", "35.0 ms", "498.1 KB", "374.3 KB",
            "19 paths", "123.6 KB", "80.91 MiB", "100.00 MiB",
        ];
        for s in fixed.map(String::from).into_iter().chain(das) {
            assert!(out.contains(s.trim_end()), "{s:?} missing from\n{out}");
        }
    }

    #[test]
    fn a_longer_verifier_list_stays_aligned() {
        let cfg = Config::data_12();
        let verifier = stages(&[("a", 1.0), ("b", 2.0), ("c", 3.0), ("d", 4.0), ("a much longer stage name", 5.0)]);
        let out = report(&cfg, stages(&[("encode", 1500.0)]), verifier).to_string();
        check_alignment(&out);
        assert!(out.contains("a much longer stage name") && out.contains("data_12"), "{out}");
    }
}
