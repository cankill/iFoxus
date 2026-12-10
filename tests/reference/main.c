#include <stdio.h>
#include <stdlib.h>
#include "detector.h"
static int analyze(const char *image, const char *model) {
    pc_face_touch_result result;
    char *error = NULL;
    if (pc_analyze_face_touch(image, model, &result, &error)) {
        fprintf(stderr, "%s\n", error ? error : "analysis failed");
        free(error);
        return 1;
    }
    int humans = 0, faces = 0;
    if (pc_analyze_presence(image, &humans, &faces, &error)) {
        fprintf(stderr, "%s\n", error ? error : "presence analysis failed");
        free(error);
        return 1;
    }
    printf("%d %d ", humans, faces);
    printf("%d %d %d %d %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g\n",
          result.faces, result.hands, result.pose_mode, result.classifier_available,
          result.score, result.classifier_score, result.region_x, result.region_y,
          result.region_width, result.region_height, result.chin_proximity, result.pinch_closeness,
          result.landmark_confidence, result.normalized_tip_distance, result.hand_scale,
          result.thumb_confidence, result.index_confidence, result.middle_confidence);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 3 || argc % 2 == 0) {
        fprintf(stderr, "usage: reference image model [image model ...]\n");
        return 2;
    }
    for (int i = 1; i < argc; i += 2) {
        if (analyze(argv[i], argv[i + 1]) != 0) {
            return 1;
        }
    }
    return 0;
}
