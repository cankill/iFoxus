use objc2_core_foundation::{CGPoint, CGRect, CGSize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    ThumbIndex,
    IndexMiddle,
}

#[derive(Debug)]
pub struct Pinch {
    pub pose: Pose,
    pub score: f64,
    pub region: CGRect,
    pub chin_proximity: f64,
    pub pinch_closeness: f64,
    pub landmark_confidence: f64,
    pub normalized_tip_distance: f64,
    pub hand_scale: f64,
    pub thumb_confidence: f64,
    pub index_confidence: f64,
    pub middle_confidence: f64,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Landmark {
    pub location: CGPoint,
    pub confidence: f64,
}

pub(crate) struct Hand {
    pub thumb: Landmark,
    pub index: Landmark,
    pub middle: Landmark,
    pub wrist: Landmark,
    pub middle_mcp: Landmark,
}

pub(crate) struct Face {
    pub bounds: CGRect,
    pub chin: CGPoint,
    pub confidence: f64,
}

fn distance(a: CGPoint, b: CGPoint) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

impl Face {
    fn chin_region(&self) -> CGRect {
        let CGRect { origin, size } = self.bounds;
        let center = origin.x + size.width * 0.5;
        let x = (center - size.width * 0.95).max(0.);
        let y = (origin.y - size.height * 0.42).max(0.);
        let right = (center + size.width * 0.95).min(1.);
        let top = (origin.y + size.height * 0.72).min(1.);
        CGRect::new(CGPoint::new(x, y), CGSize::new(right - x, top - y))
    }

    pub(crate) fn consider(&self, hand: &Hand, best: &mut Option<Pinch>) {
        let mut scale = self.bounds.size.width;
        if hand.wrist.confidence >= 0.3 && hand.middle_mcp.confidence >= 0.3 {
            scale = scale.max(distance(hand.wrist.location, hand.middle_mcp.location));
        }
        let pairs = [
            (Pose::ThumbIndex, hand.thumb, hand.index, 0.16, 0.30),
            (Pose::IndexMiddle, hand.index, hand.middle, 0.20, 0.25),
        ];
        for (pose, first, second, max_spacing, min_confidence) in pairs {
            if pose == Pose::IndexMiddle && hand.thumb.confidence >= 0.45 {
                continue;
            }
            let confidence = first.confidence.min(second.confidence);
            if confidence < min_confidence {
                continue;
            }
            let spacing = distance(first.location, second.location);
            if spacing > scale * max_spacing {
                continue;
            }
            let dx = (first.location.x + second.location.x) * 0.5 - self.chin.x;
            let dy = (first.location.y + second.location.y) * 0.5 - self.chin.y;
            if !(-0.26..=0.24).contains(&(dy / self.bounds.size.height)) {
                continue;
            }
            let chin_distance =
                (dx / (self.bounds.size.width * 0.42)).hypot(dy / (self.bounds.size.height * 0.28));
            if chin_distance > 1. {
                continue;
            }
            let chin_proximity = 1. - chin_distance;
            let pinch_closeness = 1. - spacing / (scale * max_spacing);
            let confidence = self.confidence.min(confidence);
            let score = 0.35 + 0.35 * chin_proximity + 0.20 * pinch_closeness + 0.10 * confidence;
            if best.as_ref().is_some_and(|current| current.score >= score) {
                continue;
            }
            *best = Some(Pinch {
                pose,
                score,
                region: self.chin_region(),
                chin_proximity,
                pinch_closeness,
                landmark_confidence: confidence,
                normalized_tip_distance: spacing / scale,
                hand_scale: scale,
                thumb_confidence: hand.thumb.confidence,
                index_confidence: hand.index.confidence,
                middle_confidence: hand.middle.confidence,
            });
        }
    }
}
