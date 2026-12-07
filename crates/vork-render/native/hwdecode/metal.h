#pragma once

#import <CoreVideo/CoreVideo.h>
#include <stdbool.h>

void *vork_conversion_open(void *device, const char *shader);
void vork_conversion_close(void *conversion);
bool vork_conversion_frame(void *conversion, CVPixelBufferRef pixels, int matrix, void *output);
