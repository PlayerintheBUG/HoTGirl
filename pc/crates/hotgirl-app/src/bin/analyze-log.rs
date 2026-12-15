//! Reads a CSV recorded by hotgirl-app
//! (recv_ns,event_ns,seq,qx,qy,qz,qw,accuracy; a header line is skipped)
//! and prints measurement statistics: rate, packet loss, jitter, transport
//! delay and yaw drift.
//!
//! Usage: analyze-log <file.csv>

use std::io::{BufRead, BufReader};

use hotgirl_core::HeadFrame;

struct Row {
    recv_ns: i64,
    event_ns: i64,
    seq: u16,
    quat: [f32; 4],
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: analyze-log <file.csv>");
    let file = std::fs::File::open(&path).expect("open csv");
    let rows: Vec<Row> = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let parts: Vec<&str> = l.split(',').collect();
            if parts.len() != 8 {
                return None;
            }
            let n = |i: usize| -> Option<f64> { parts[i].trim().parse::<f64>().ok() };
            Some(Row {
                recv_ns: n(0)? as i64,
                event_ns: n(1)? as i64,
                seq: n(2)? as u16,
                quat: [n(3)? as f32, n(4)? as f32, n(5)? as f32, n(6)? as f32],
            })
        })
        .collect();

    if rows.len() < 10 {
        eprintln!("Troppi pochi campioni ({})", rows.len());
        return;
    }

    println!("Campioni: {}", rows.len());

    let duration_s = (rows.last().unwrap().recv_ns - rows.first().unwrap().recv_ns) as f64 / 1e9;
    println!("Durata: {duration_s:.1} s");
    println!("Frequenza media: {:.1} Hz", rows.len() as f64 / duration_s);

    let mut lost = 0u64;
    for pair in rows.windows(2) {
        let gap = pair[1].seq.wrapping_sub(pair[0].seq);
        if gap > 1 && gap < 60_000 {
            lost += (gap - 1) as u64;
        }
    }
    let total = rows.len() as f64 + lost as f64;
    println!(
        "Pacchetti persi: {lost} ({:.2}%)",
        100.0 * lost as f64 / total
    );

    let mut deltas: Vec<f64> = rows
        .windows(2)
        .map(|p| (p[1].recv_ns - p[0].recv_ns) as f64 / 1e6)
        .collect();
    deltas.sort_by(|a, b| a.total_cmp(b));
    let mean_ms = deltas.iter().sum::<f64>() / deltas.len() as f64;
    let var = deltas.iter().map(|d| (d - mean_ms).powi(2)).sum::<f64>() / deltas.len() as f64;
    let p95 = deltas[((deltas.len() - 1) as f64 * 0.95).round() as usize];
    println!(
        "Inter-arrivo: medio {:.2} ms, jitter (std) {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        mean_ms,
        var.sqrt(),
        p95,
        *deltas.last().unwrap()
    );

    let delays: Vec<f64> = rows
        .iter()
        .map(|r| (r.recv_ns - r.event_ns) as f64 / 1e6)
        .collect();
    let dmean = delays.iter().sum::<f64>() / delays.len() as f64;
    let dvar = delays.iter().map(|d| (d - dmean).powi(2)).sum::<f64>() / delays.len() as f64;
    println!(
        "Ritardo trasporto (recv−event): medio {:.2} ms, std {:.2} ms",
        dmean,
        dvar.sqrt()
    );

    // Yaw about the true vertical, relative to the first sample.
    let mut frame = HeadFrame::default();
    let yaws: Vec<f64> = rows.iter().map(|r| frame.pose(r.quat).yaw_deg).collect();
    let unwrapped = unwrap_degrees(&yaws);

    // Fit against event time (seconds), not sample index, so lost packets do
    // not distort the slope.
    let t0 = rows[0].event_ns;
    let ts: Vec<f64> = rows
        .iter()
        .map(|r| (r.event_ns - t0) as f64 / 1e9)
        .collect();
    let (slope_deg_per_s, intercept) = linear_fit(&ts, &unwrapped);
    println!(
        "Deriva yaw: {:.3} °/min (fit lineare)",
        slope_deg_per_s * 60.0
    );

    let residuals: Vec<f64> = ts
        .iter()
        .zip(&unwrapped)
        .map(|(t, y)| y - (intercept + slope_deg_per_s * t))
        .collect();
    let rvar = residuals.iter().map(|d| d.powi(2)).sum::<f64>() / residuals.len() as f64;
    let rmax = residuals.iter().fold(0.0f64, |m, d| m.max(d.abs()));
    println!(
        "Yaw senza deriva: std {:.3}°, max |Δ| {:.3}°",
        rvar.sqrt(),
        rmax
    );
}

/// Removes the ±360° jumps of an angle series wrapped to (-180, 180].
fn unwrap_degrees(angles: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(angles.len());
    let mut offset = 0.0;
    let mut prev: Option<f64> = None;
    for &a in angles {
        if let Some(p) = prev {
            let d = a - p;
            if d > 180.0 {
                offset -= 360.0;
            } else if d < -180.0 {
                offset += 360.0;
            }
        }
        prev = Some(a);
        out.push(a + offset);
    }
    out
}

/// Least-squares line `y = intercept + slope * x`; returns `(slope, intercept)`.
fn linear_fit(xs: &[f64], ys: &[f64]) -> (f64, f64) {
    let n = xs.len() as f64;
    let xm = xs.iter().sum::<f64>() / n;
    let ym = ys.iter().sum::<f64>() / n;
    let cov: f64 = xs.iter().zip(ys).map(|(x, y)| (x - xm) * (y - ym)).sum();
    let varx: f64 = xs.iter().map(|x| (x - xm).powi(2)).sum();
    let slope = if varx > 0.0 { cov / varx } else { 0.0 };
    (slope, ym - slope * xm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwrap_crosses_180() {
        let got = unwrap_degrees(&[170.0, 179.0, -172.0, -160.0, 175.0]);
        assert_eq!(got, vec![170.0, 179.0, 188.0, 200.0, 175.0]);
    }

    #[test]
    fn unwrap_crosses_minus_180() {
        let got = unwrap_degrees(&[-170.0, -179.0, 172.0]);
        assert_eq!(got, vec![-170.0, -179.0, -188.0]);
    }

    #[test]
    fn fit_line() {
        let (slope, intercept) = linear_fit(&[0.0, 1.0, 2.0], &[1.0, 3.0, 5.0]);
        assert!((slope - 2.0).abs() < 1e-12);
        assert!((intercept - 1.0).abs() < 1e-12);
    }
}
