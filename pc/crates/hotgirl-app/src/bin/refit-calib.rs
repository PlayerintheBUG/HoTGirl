//! Re-fits a calibration log (`hotgirl-calib-*.csv`) with every model and,
//! when the log has test or drift rows after the last calibration, measures
//! each model on them.
//!
//! Usage: refit-calib <log.csv> [diagonal in inches, default 27]

use hotgirl_core::calib::{self, CalPoint, Model};
use hotgirl_core::Pose;

struct Row {
    phase: String,
    target: [f64; 2],
    size: [f64; 2],
    pose: Pose,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(path) = args.get(1) else {
        eprintln!("uso: refit-calib <hotgirl-calib-….csv> [diagonale in pollici=27]");
        std::process::exit(2);
    };
    let diagonal: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(27.0);
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("impossibile leggere {path}: {e}");
            std::process::exit(1);
        }
    };

    // Calibrations are runs of "calibrazione" rows; tests belong to the
    // calibration before them.
    let mut blocks: Vec<(Vec<Row>, Vec<Row>)> = Vec::new();
    let mut in_cal = false;
    for line in text.lines().skip(1) {
        if line.starts_with('#') {
            // The summary written at the end of each calibration.
            in_cal = false;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(',').collect();
        if f.len() < 9 {
            continue;
        }
        let num = |i: usize| f[i].parse::<f64>().unwrap_or(f64::NAN);
        let row = Row {
            phase: f[0].to_string(),
            target: [num(2), num(3)],
            size: [num(4), num(5)],
            pose: Pose {
                yaw_deg: num(6),
                pitch_deg: num(7),
                roll_deg: num(8),
                ..Pose::default()
            },
        };
        match row.phase.as_str() {
            "calibrazione" => {
                if !in_cal {
                    blocks.push((Vec::new(), Vec::new()));
                    in_cal = true;
                }
                blocks.last_mut().unwrap().0.push(row);
            }
            "test" | "deriva" => {
                in_cal = false;
                if let Some(b) = blocks.last_mut() {
                    b.1.push(row);
                }
            }
            _ => in_cal = false,
        }
    }

    for (i, (cal, tests)) in blocks.iter().enumerate() {
        let size = cal[0].size;
        let mm = diagonal * 25.4 / size[0].hypot(size[1]);
        let points: Vec<CalPoint> = cal
            .iter()
            .map(|r| CalPoint {
                target: r.target,
                pose: r.pose,
            })
            .collect();
        println!(
            "Calibrazione {} ({} punti, {} test, {:.3} mm/px)",
            i + 1,
            points.len(),
            tests.len(),
            mm
        );
        for model in [Model::A, Model::B, Model::C] {
            let Some(rep) = calib::calibrate(&points, model, Some(mm)) else {
                println!("  {:<24} non calcolabile", model.label());
                continue;
            };
            print!(
                "  {:<24} punti esclusi: mediana {:5.2}°  RMS {:5.2}°  max {:5.2}°",
                model.label(),
                rep.loo_median_deg(),
                rep.loo_rms_deg(),
                rep.loo_max_deg()
            );
            if !tests.is_empty() {
                let c = &rep.calibration;
                let mut deg = Vec::new();
                let mut px = Vec::new();
                for t in tests.iter().filter(|t| t.phase == "test") {
                    deg.push(
                        c.angular_error_deg(&t.pose, t.target)
                            .unwrap_or(f64::INFINITY),
                    );
                    px.push(c.pixel_error(&t.pose, t.target).unwrap_or(f64::INFINITY));
                }
                if !deg.is_empty() {
                    let max = deg.iter().copied().fold(0.0, f64::max);
                    print!(
                        "   test: mediana {:5.2}° ({:4.0} px, {:3.0} mm)  max {:5.2}°",
                        calib::median(deg),
                        calib::median(px.clone()),
                        calib::median(px) * mm,
                        max
                    );
                }
            }
            if let calib::Geometry::Pivot(g) = &rep.calibration.geometry {
                print!(
                    "   [distanza {:.0} mm, occhi rispetto al perno ({:.0}, {:.0}, {:.0}) mm]",
                    g.distance_mm(),
                    g.eye.x,
                    g.eye.y,
                    g.eye.z
                );
            }
            println!();
        }
    }
}
