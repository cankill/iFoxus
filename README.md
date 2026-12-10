# iFocus

The macOS detector analyzes one local image at a time. Apple Vision supplies face and hand landmarks. A compiled Core ML classifier, when supplied, scores the chin crop only after a geometric match.

## Compatibility baseline

Compare on the same Mac and macOS version with Go commit `7701f25` of `cankill/parental-control`, using identical images and model. Counts, pose mode and threshold decisions must match exactly. The absolute tolerance is 0.000001 for normalized geometry and pose scores, and 0.0001 for the classifier probability. These tolerances are for comparing numeric results. Runtime threshold decisions use the original scores.

Run `cargo test --locked` on macOS with access to Apple Vision and Core ML. Run the differential test with `tests/reference/compare.sh /path/to/parental-control`. To test another already compiled classifier, pass its directory as the second argument. The script builds the Objective-C reference from the pinned Go commit in a temporary directory and runs both detectors on the same fixtures.

The portrait in the test suite is generated, and the blue-tinted frame is derived from it. The tiny SyntheticTint model was trained with the original Swift trainer on two sets of tinted copies of the generated frame. It deliberately separates tints so tests cover both sides of the probability threshold. It is exclusively a test fixture.
