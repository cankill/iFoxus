//! Choose and debounce a gesture from a batch of already analyzed frames.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Alert,
    ActiveLearning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub frame: usize,
    pub reason: Reason,
}

pub struct Thresholds {
    pub geometry: f64,
    pub classifier: f64,
    pub learning: f64,
}

impl Thresholds {
    pub fn from_percent(geometry: u32, classifier: u32, learning: u32) -> Self {
        let percent = |p| if (50..=99).contains(&p) { p } else { 80 };
        let classifier = percent(classifier);
        let learning = if (10..classifier).contains(&learning) {
            learning
        } else {
            40
        };
        Self {
            geometry: f64::from(percent(geometry)) / 100.,
            classifier: f64::from(classifier) / 100.,
            learning: f64::from(learning) / 100.,
        }
    }

    /// Pairs are (geometry score, optional watch probability) in capture order.
    pub fn select(&self, frames: &[(f64, Option<f64>)], with_model: bool) -> Option<Candidate> {
        let best = |reason, min, max| {
            let mut count = 0;
            let mut selected = None;
            for (index, &(geometry, probability)) in frames.iter().enumerate() {
                if geometry < self.geometry {
                    continue;
                }
                let score = if with_model {
                    let Some(score) = probability.filter(|p| (min..max).contains(p)) else {
                        continue;
                    };
                    score
                } else {
                    geometry
                };
                count += 1;
                if selected.is_none_or(|(_, prev)| score > prev) {
                    selected = Some((index, score));
                }
            }
            selected
                .filter(|_| count >= 2)
                .map(|(frame, _)| Candidate { frame, reason })
        };
        best(Reason::Alert, self.classifier, 1.01).or_else(|| {
            if with_model {
                best(Reason::ActiveLearning, self.learning, self.classifier)
            } else {
                None
            }
        })
    }
}

#[derive(Default)]
pub struct GestureState {
    held: bool,
    clear_checks: u8,
    last_alert: Option<Duration>,
    last_learning: Option<Duration>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Decision {
    pub visual_signal: bool,
    pub candidate: Option<Candidate>,
}

impl GestureState {
    /// Supply elapsed time from a single monotonic clock.
    pub fn observe(
        &mut self,
        candidate: Option<Candidate>,
        with_model: bool,
        now: Duration,
        alert_cooldown: Duration,
        learning_cooldown: Duration,
    ) -> Decision {
        let Some(candidate) = candidate else {
            self.clear_checks = self.clear_checks.saturating_add(1);
            if self.clear_checks >= 2 {
                self.held = false;
            }
            return Decision::default();
        };
        self.clear_checks = 0;
        if self.held {
            return Decision::default();
        }
        let (previous, wait) = match candidate.reason {
            Reason::Alert => (self.last_alert, alert_cooldown),
            Reason::ActiveLearning => (self.last_learning, learning_cooldown),
        };
        let suppressed = previous.is_some_and(|last| now.saturating_sub(last) < wait);
        self.held = suppressed;
        Decision {
            visual_signal: with_model && candidate.reason == Reason::Alert,
            candidate: (!suppressed).then_some(candidate),
        }
    }

    /// Commit after the caller successfully records and delivers the event.
    pub fn delivered(&mut self, reason: Reason, now: Duration) {
        self.held = true;
        match reason {
            Reason::Alert => self.last_alert = Some(now),
            Reason::ActiveLearning => self.last_learning = Some(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_confirmations_select_the_first_best_frame_with_alert_priority() {
        let settings = Thresholds::from_percent(60, 80, 40);
        let frames = [
            (0.85, Some(0.70)),
            (0.9, Some(0.80)),
            (0.99, Some(0.80)),
            (0.9, Some(0.46)),
        ];
        assert_eq!(
            settings.select(&frames, true),
            Some(Candidate {
                frame: 1,
                reason: Reason::Alert
            })
        );
        assert_eq!(settings.select(&frames[2..], true), None);
        assert_eq!(
            settings.select(&[frames[0], frames[3]], true),
            Some(Candidate {
                frame: 0,
                reason: Reason::ActiveLearning
            })
        );
        assert_eq!(
            settings.select(&frames, false),
            Some(Candidate {
                frame: 2,
                reason: Reason::Alert
            })
        );
        assert_eq!(settings.select(&[(0.2, Some(1.)), frames[1]], true), None);
    }
    #[test]
    fn held_gestures_rearm_after_two_clear_checks_and_cooldowns_are_independent() {
        let mut state = GestureState::default();
        let alert = Candidate {
            frame: 0,
            reason: Reason::Alert,
        };
        let learn = Candidate {
            frame: 1,
            reason: Reason::ActiveLearning,
        };
        let step = |s: &mut GestureState, c, t| {
            s.observe(
                c,
                true,
                Duration::from_secs(t),
                Duration::from_secs(30),
                Duration::from_secs(1800),
            )
        };
        assert!(step(&mut state, Some(alert), 0).visual_signal);
        state.delivered(Reason::Alert, Duration::ZERO);
        assert_eq!(step(&mut state, None, 1), Decision::default());
        assert_eq!(step(&mut state, Some(alert), 2), Decision::default());
        step(&mut state, None, 3);
        step(&mut state, None, 4);
        assert_eq!(
            step(&mut state, Some(alert), 5),
            Decision {
                visual_signal: true,
                candidate: None
            }
        );
        step(&mut state, None, 6);
        step(&mut state, None, 7);
        assert_eq!(
            step(&mut state, Some(learn), 8),
            Decision {
                visual_signal: false,
                candidate: Some(learn)
            }
        );
        state.delivered(Reason::ActiveLearning, Duration::from_secs(8));
        step(&mut state, None, 9);
        step(&mut state, None, 10);
        assert_eq!(step(&mut state, Some(alert), 30).candidate, Some(alert));
    }
}
