//! Frame-level presence and chin-pinch detection using local macOS Vision and Core ML.
#![cfg(target_os = "macos")]

mod geometry;
pub mod review;
use geometry::{Face, Hand, Landmark};
pub use geometry::{Pinch, Pose};

use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_core_foundation::{CFURL, CGPoint, CGRect};
use objc2_core_ml::{MLComputeUnits, MLModel, MLModelConfiguration};
use objc2_foundation::{NSArray, NSDictionary, NSURL};
use objc2_image_io::CGImageSource;
use objc2_vision::*;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct ChinDetector {
    model: Option<(PathBuf, Retained<VNCoreMLModel>)>,
}

#[derive(Debug, Default)]
pub struct Detection {
    pub faces: usize,
    pub hands: usize,
    pub pinch: Option<Pinch>,
    /// None when the geometry gate did not match or no model was supplied.
    pub watch_probability: Option<f64>,
}

impl Detection {
    /// Whether this individual frame clears the requested geometry and optional model gates.
    pub fn meets_thresholds(&self, geometry: f64, watch: Option<f64>) -> bool {
        self.pinch
            .as_ref()
            .is_some_and(|pinch| pinch.score >= geometry)
            && watch.is_none_or(|threshold| self.watch_probability.is_some_and(|p| p >= threshold))
    }
}

fn hand_landmarks(hand: &VNHumanHandPoseObservation) -> Hand {
    let point = |joint| {
        // All joint names below come from Vision's hand-pose API.
        unsafe { hand.recognizedPointForJointName_error(joint) }
            .map(|p| unsafe {
                Landmark {
                    location: p.location(),
                    confidence: p.confidence().into(),
                }
            })
            .unwrap_or_default()
    };
    unsafe {
        Hand {
            thumb: point(VNHumanHandPoseObservationJointNameThumbTip),
            index: point(VNHumanHandPoseObservationJointNameIndexTip),
            middle: point(VNHumanHandPoseObservationJointNameMiddleTip),
            wrist: point(VNHumanHandPoseObservationJointNameWrist),
            middle_mcp: point(VNHumanHandPoseObservationJointNameMiddleMCP),
        }
    }
}

fn face_geometry(observation: &VNFaceObservation) -> Option<Face> {
    // Vision owns the point buffer. Keep the retained contour alive while reading it.
    unsafe {
        let bounds = observation.boundingBox();
        if bounds.size.width <= 0. || bounds.size.height <= 0. {
            return None;
        }
        let contour = observation.landmarks()?.faceContour()?;
        let count = contour.pointCount();
        if count == 0 {
            return None;
        }
        let points = contour.normalizedPoints();
        if points.is_null() {
            return None;
        }
        let chin = std::slice::from_raw_parts(points, count)
            .iter()
            .map(|p| {
                CGPoint::new(
                    bounds.origin.x + p.x * bounds.size.width,
                    bounds.origin.y + p.y * bounds.size.height,
                )
            })
            .reduce(|a, b| if b.y < a.y { b } else { a })?;
        Some(Face {
            bounds,
            chin,
            confidence: observation.confidence().into(),
        })
    }
}

/// Aggregate observations for one supplied image.
#[derive(Debug, PartialEq, Eq)]
pub struct Presence {
    pub humans: usize,
    pub faces: usize,
}

impl Presence {
    pub fn present(&self) -> bool {
        self.humans > 0 || self.faces > 0
    }
}

pub fn analyze_presence(path: &Path) -> Result<Presence, String> {
    autoreleasepool(|_| presence_in_frame(image_handler(path)?.as_ref()))
}

pub fn presence_in_sample(sample: &objc2_core_media::CMSampleBuffer) -> Result<Presence, String> {
    autoreleasepool(|_| presence_in_frame(&sample_handler(sample)))
}

fn sample_handler(sample: &objc2_core_media::CMSampleBuffer) -> Retained<VNImageRequestHandler> {
    unsafe {
        VNImageRequestHandler::initWithCMSampleBuffer_options(
            VNImageRequestHandler::alloc(),
            sample,
            &NSDictionary::new(),
        )
    }
}

fn presence_in_frame(handler: &VNImageRequestHandler) -> Result<Presence, String> {
    let humans = unsafe { VNDetectHumanRectanglesRequest::new() };
    unsafe { humans.setUpperBodyOnly(true) };
    let faces = unsafe { VNDetectFaceRectanglesRequest::new() };
    handler
        .performRequests_error(&NSArray::<VNRequest>::from_slice(&[&humans, &faces]))
        .map_err(|error| error.to_string())?;
    Ok(Presence {
        humans: unsafe { humans.results() }.map_or(0, |results| results.len()),
        faces: unsafe { faces.results() }.map_or(0, |results| results.len()),
    })
}

/// Write frame zero of a selected training image as a JPEG without source-file metadata.
pub fn training_jpeg(input: &Path, destination: &Path) -> Result<(), String> {
    use objc2_core_foundation::CFString;
    use objc2_image_io::CGImageDestination;
    let input = CFURL::from_file_path(input).ok_or("invalid training image path")?;
    let destination = CFURL::from_file_path(destination).ok_or("invalid output path")?;
    unsafe {
        let source =
            CGImageSource::with_url(&input, None).ok_or("could not read training image")?;
        let image = source
            .image_at_index(0, None)
            .ok_or("could not decode training image")?;
        let jpeg =
            CGImageDestination::with_url(&destination, &CFString::from_str("public.jpeg"), 1, None)
                .ok_or("could not create training JPEG")?;
        jpeg.add_image(&image, None);
        if !jpeg.finalize() {
            return Err("could not finish training JPEG".into());
        }
    }
    Ok(())
}

fn image_handler(path: &Path) -> Result<Retained<VNImageRequestHandler>, String> {
    let url = CFURL::from_file_path(path).ok_or("invalid image path")?;
    // Decode frame zero to a CGImage with ImageIO's default options, as in the Go detector.
    let source = unsafe { CGImageSource::with_url(&url, None) }.ok_or("could not read image")?;
    let image = unsafe { source.image_at_index(0, None) }.ok_or("could not decode image")?;
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &image,
            &NSDictionary::new(),
        )
    };
    Ok(handler)
}

impl ChinDetector {
    pub fn analyze(&mut self, path: &Path, model: Option<&Path>) -> Result<Detection, String> {
        let model = model.filter(|p| !p.as_os_str().is_empty());
        autoreleasepool(|_| self.analyze_frame(image_handler(path)?.as_ref(), model))
    }

    pub fn load_model(&mut self, path: &Path) -> Result<(), String> {
        self.classifier(path).map(|_| ())
    }

    /// Analyze a borrowed camera sample before AVFoundation recycles its buffer.
    pub fn analyze_sample(
        &mut self,
        sample: &objc2_core_media::CMSampleBuffer,
        model: &Path,
    ) -> Result<Detection, String> {
        autoreleasepool(|_| {
            let handler = sample_handler(sample);
            self.analyze_frame(&handler, Some(model))
        })
    }

    fn analyze_frame(
        &mut self,
        handler: &VNImageRequestHandler,
        model: Option<&Path>,
    ) -> Result<Detection, String> {
        let faces = unsafe { VNDetectFaceLandmarksRequest::new() };
        let hands = unsafe { VNDetectHumanHandPoseRequest::new() };
        unsafe { hands.setMaximumHandCount(2) };
        handler
            .performRequests_error(&NSArray::<VNRequest>::from_slice(&[&faces, &hands]))
            .map_err(|e| e.to_string())?;
        let faces = unsafe { faces.results() }.unwrap_or_else(NSArray::new);
        let hands = unsafe { hands.results() }.unwrap_or_else(NSArray::new);
        let mut result = Detection {
            faces: faces.len(),
            hands: hands.len(),
            ..Detection::default()
        };
        let hands: Vec<_> = hands.iter().map(|hand| hand_landmarks(&hand)).collect();
        for face in faces.iter().filter_map(|face| face_geometry(&face)) {
            for hand in &hands {
                face.consider(hand, &mut result.pinch);
            }
        }
        if let (Some(pinch), Some(path)) = (&result.pinch, model) {
            let classifier = self.classifier(path)?;
            result.watch_probability = Some(classify(handler, classifier, pinch.region)?);
        }
        Ok(result)
    }

    fn classifier(&mut self, path: &Path) -> Result<&VNCoreMLModel, String> {
        if self.model.as_ref().is_none_or(|(cached, _)| cached != path) {
            let url = NSURL::from_directory_path(path).ok_or("invalid model directory")?;
            // Use the compiled classifier with the same compute-unit selection as the reference.
            let classifier = unsafe {
                let config = MLModelConfiguration::new();
                config.setComputeUnits(MLComputeUnits::All);
                let model = MLModel::modelWithContentsOfURL_configuration_error(&url, &config)
                    .map_err(|e| e.to_string())?;
                VNCoreMLModel::modelForMLModel_error(&model).map_err(|e| e.to_string())?
            };
            self.model = Some((path.to_owned(), classifier));
        }
        Ok(&self.model.as_ref().expect("model loaded above").1)
    }
}

fn classify(
    handler: &VNImageRequestHandler,
    model: &VNCoreMLModel,
    region: CGRect,
) -> Result<f64, String> {
    // The normalized ROI is clamped to the image by chin_region.
    let request = unsafe { VNCoreMLRequest::initWithModel(VNCoreMLRequest::alloc(), model) };
    unsafe {
        request.setImageCropAndScaleOption(VNImageCropAndScaleOption::ScaleFill);
        request.setRegionOfInterest(region);
    }
    handler
        .performRequests_error(&NSArray::<VNRequest>::from_slice(&[&request]))
        .map_err(|e| e.to_string())?;
    let results = unsafe { request.results() }.unwrap_or_else(NSArray::new);
    for observation in results.iter() {
        let class = observation
            .downcast_ref::<VNClassificationObservation>()
            .ok_or("model did not return classification observations")?;
        if unsafe { class.identifier() }.to_string() == "watch" {
            return Ok(f64::from(unsafe { class.confidence() }));
        }
    }
    Ok(0.)
}
