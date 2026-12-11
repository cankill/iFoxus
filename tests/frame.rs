#![cfg(target_os = "macos")]

use ifocus_vision::ChinDetector;

#[test]
fn missing_image_returns_an_error() {
    let mut detector = ChinDetector::default();
    assert!(
        detector
            .analyze(std::path::Path::new("no-such-frame.png"), None)
            .is_err()
    );
}

#[test]
fn blank_frame_does_not_load_a_model_or_report_a_pinch() {
    let mut detector = ChinDetector::default();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/blank.png");
    let result = detector
        .analyze(&path, Some(std::path::Path::new("absent.mlmodelc")))
        .unwrap();
    assert_eq!((result.faces, result.hands), (0, 0));
    assert!(result.pinch.is_none());
    assert!(result.watch_probability.is_none());
}

#[test]
fn synthetic_pinch_matches_geometry_without_a_classifier() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pinch.jpg");
    let mut detector = ChinDetector::default();
    let result = detector.analyze(&path, None).unwrap();
    assert_eq!((result.faces, result.hands), (1, 1));
    assert!(result.meets_thresholds(0.60, None));
    assert!(!result.meets_thresholds(0.60, Some(0.80)));
    let empty = detector
        .analyze(&path, Some(std::path::Path::new("")))
        .unwrap();
    assert!(empty.meets_thresholds(0.60, None));
    assert!(empty.watch_probability.is_none());
    assert!(
        detector
            .analyze(&path, Some(std::path::Path::new("missing.mlmodelc")))
            .is_err()
    );
}

#[test]
fn model_gate_distinguishes_two_synthetic_frames() {
    use objc2_core_ml::MLModel;
    use objc2_foundation::NSURL;
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let source = NSURL::from_file_path(fixtures.join("SyntheticTint.mlmodel")).unwrap();
    // Core ML compiles our synthetic test model into a new temporary directory.
    #[allow(deprecated)] // The synchronous compile API keeps this isolated test on one thread.
    let compiled = unsafe { MLModel::compileModelAtURL_error(&source) }
        .unwrap()
        .to_file_path()
        .unwrap();
    let mut detector = ChinDetector::default();
    for (name, positive) in [("pinch.jpg", true), ("cool-pinch.jpg", false)] {
        let result = detector
            .analyze(&fixtures.join(name), Some(&compiled))
            .unwrap();
        assert!(result.meets_thresholds(0.60, None));
        assert!(result.watch_probability.is_some());
        assert_eq!(result.meets_thresholds(0.60, Some(0.8)), positive);
    }
    drop(detector);
    std::fs::remove_dir_all(compiled).unwrap();
}

#[test]
fn presence_counts_an_empty_frame_and_a_generated_portrait() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let blank = ifocus_vision::analyze_presence(&fixtures.join("blank.png")).unwrap();
    assert_eq!((blank.humans, blank.faces), (0, 0));
    assert!(!blank.present());
    let portrait = ifocus_vision::analyze_presence(&fixtures.join("pinch.jpg")).unwrap();
    assert_eq!(portrait.faces, 1);
    assert!(portrait.present());
    assert!(ifocus_vision::analyze_presence(&fixtures.join("missing.png")).is_err());
}

#[test]
fn camera_samples_match_positive_and_negative_file_decisions() {
    use objc2_core_foundation::CFRetained;
    use objc2_core_image::{CIContext, CIImage};
    use objc2_core_media::*;
    use objc2_core_ml::MLModel;
    use objc2_core_video::{CVPixelBufferCreate, kCVPixelFormatType_32BGRA};
    use objc2_foundation::NSURL;
    use std::ptr::{NonNull, null, null_mut};
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let source = NSURL::from_file_path(fixtures.join("SyntheticTint.mlmodel")).unwrap();
    #[allow(deprecated)]
    let model = unsafe { MLModel::compileModelAtURL_error(&source) }
        .unwrap()
        .to_file_path()
        .unwrap();
    let mut detector = ChinDetector::default();
    detector.load_model(&model).unwrap();
    for file in ["pinch.jpg", "cool-pinch.jpg", "blank.png"] {
        let path = fixtures.join(file);
        let from_file = detector.analyze(&path, Some(&model)).unwrap();
        // Create-rule results are adopted exactly once. The sample retains its backing buffer.
        let sample = unsafe {
            let image =
                CIImage::imageWithContentsOfURL(&NSURL::from_file_path(&path).unwrap()).unwrap();
            let size = image.extent().size;
            let mut pixels = null_mut();
            assert_eq!(
                CVPixelBufferCreate(
                    None,
                    size.width as _,
                    size.height as _,
                    kCVPixelFormatType_32BGRA,
                    None,
                    NonNull::from(&mut pixels)
                ),
                0
            );
            let pixels = CFRetained::from_raw(NonNull::new(pixels).unwrap());
            CIContext::contextWithOptions(None).render_toCVPixelBuffer(&image, &pixels);
            let mut format = null();
            assert_eq!(
                CMVideoFormatDescriptionCreateForImageBuffer(
                    None,
                    &pixels,
                    NonNull::from(&mut format)
                ),
                0
            );
            let format = CFRetained::from_raw(NonNull::new(format.cast_mut()).unwrap());
            let mut timing = kCMTimingInfoInvalid;
            timing.presentationTimeStamp = kCMTimeZero;
            let mut sample = null_mut();
            assert_eq!(
                CMSampleBuffer::create_ready_with_image_buffer(
                    None,
                    &pixels,
                    &format,
                    NonNull::from(&mut timing),
                    NonNull::from(&mut sample)
                ),
                0
            );
            CFRetained::from_raw(NonNull::new(sample).unwrap())
        };
        assert_eq!(
            ifocus_vision::presence_in_sample(&sample).unwrap(),
            ifocus_vision::analyze_presence(&path).unwrap(),
            "{file}"
        );
        let from_camera = detector.analyze_sample(&sample, &model).unwrap();
        assert_eq!(
            (from_camera.faces, from_camera.hands),
            (from_file.faces, from_file.hands),
            "{file}"
        );
        assert_eq!(
            from_camera.meets_thresholds(0.60, Some(0.80)),
            from_file.meets_thresholds(0.60, Some(0.80)),
            "{file}"
        );
    }
    drop(detector);
    std::fs::remove_dir_all(model).unwrap();
}
