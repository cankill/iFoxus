#![cfg(target_os = "macos")]

use ifocus_vision::{ChinDetector, Pose};
use std::{env, path::Path, process::Command};

#[test]
#[ignore = "run tests/reference/compare.sh against a checkout of the Go project"]
fn compare_frame_outputs_to_go_baseline() {
    let reference = env::var_os("IFOCUS_REFERENCE").unwrap();
    let model = env::var_os("IFOCUS_MODEL").unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut detector = ChinDetector::default();
    // Run the same sequence in one process per implementation, including warmup.
    let warmup = fixtures.join("pinch.jpg");
    let images = ["blank.png", "pinch.jpg", "cool-pinch.jpg"];
    let mut command = Command::new(reference);
    command.arg(&warmup).arg(&model);
    for image in images {
        let frame = fixtures.join(image);
        command.arg(&frame).arg("").arg(&frame).arg(&model);
    }
    let oracle = command.output().unwrap();
    assert!(
        oracle.status.success(),
        "{}",
        String::from_utf8_lossy(&oracle.stderr)
    );
    let mut lines = std::str::from_utf8(&oracle.stdout).unwrap().lines();
    lines.next().expect("reference warmup");
    detector.analyze(&warmup, Some(Path::new(&model))).unwrap();
    ifocus_vision::analyze_presence(&warmup).unwrap();
    for image in images {
        let path = fixtures.join(image);
        for model in [None, Some(Path::new(&model))] {
            let expected: Vec<f64> = lines
                .next()
                .expect("reference frame")
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect();
            assert_eq!(expected.len(), 20);
            let result = detector.analyze(&path, model).unwrap();
            let presence = ifocus_vision::analyze_presence(&path).unwrap();
            assert_eq!(
                (presence.humans, presence.faces),
                (expected[0] as usize, expected[1] as usize)
            );
            let expected = &expected[2..];
            assert_eq!(
                (result.faces, result.hands),
                (expected[0] as usize, expected[1] as usize)
            );
            let pose = result.pinch.as_ref().map(|p| p.pose);
            assert_eq!(
                pose,
                match expected[2] as u8 {
                    0 => None,
                    1 => Some(Pose::ThumbIndex),
                    2 => Some(Pose::IndexMiddle),
                    other => panic!("unknown reference pose {other}"),
                }
            );
            assert_eq!(result.watch_probability.is_some(), expected[3] != 0.);
            let watch = result.watch_probability.unwrap_or_default();
            assert!(
                (watch - expected[5]).abs() <= 0.0001,
                "{image}: probability {watch} vs {}",
                expected[5]
            );
            assert_eq!(
                result.meets_thresholds(0.60, model.map(|_| 0.80)),
                expected[4] >= 0.60
                    && (model.is_none() || (expected[3] != 0. && expected[5] >= 0.80))
            );
            if let Some(pinch) = result.pinch {
                let numeric_fields = [
                    ("score", pinch.score, expected[4]),
                    ("x", pinch.region.origin.x, expected[6]),
                    ("y", pinch.region.origin.y, expected[7]),
                    ("width", pinch.region.size.width, expected[8]),
                    ("height", pinch.region.size.height, expected[9]),
                    ("chin proximity", pinch.chin_proximity, expected[10]),
                    ("pinch closeness", pinch.pinch_closeness, expected[11]),
                    ("confidence", pinch.landmark_confidence, expected[12]),
                    ("tip distance", pinch.normalized_tip_distance, expected[13]),
                    ("hand scale", pinch.hand_scale, expected[14]),
                    ("thumb confidence", pinch.thumb_confidence, expected[15]),
                    ("index confidence", pinch.index_confidence, expected[16]),
                    ("middle confidence", pinch.middle_confidence, expected[17]),
                ];
                for (name, actual, want) in numeric_fields {
                    assert!(
                        (actual - want).abs() <= 0.000001,
                        "{image}: {name}: {actual} vs {want}"
                    );
                }
            }
        }
    }
    assert!(lines.next().is_none());
}
