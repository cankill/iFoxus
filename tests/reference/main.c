#include <stdio.h>
#include <stdlib.h>
#include "detector.h"
int main(int argc, char **argv) {
    pc_face_touch_result result;
    char *error = NULL;
    if (argc < 2 || pc_analyze_face_touch(argv[1], argc > 2 ? argv[2] : NULL, &result, &error)) {
        fprintf(stderr, "%s\n", error ? error : "missing input");
        free(error);
        return 1;
    }
    printf("%d %d %d %d %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g\n",
          result.faces, result.hands, result.pose_mode, result.classifier_available,
          result.score, result.classifier_score, result.region_x, result.region_y,
          result.region_width, result.region_height, result.chin_proximity, result.pinch_closeness,
          result.landmark_confidence, result.normalized_tip_distance, result.hand_scale,
          result.thumb_confidence, result.index_confidence, result.middle_confidence);
    return 0;
}
