#ifndef RUSTTEF_SAVE_H
#define RUSTTEF_SAVE_H

#include "internal/terraria/save/tef_save_format.h"

_Static_assert(TEF_SAVE_MAX_SEGS == 16 && TEF_SAVE_HEADER_SIZE == 32 &&
               sizeof(tef_save_seg_t) == 16 && TEF_SAVE_VERSION == 1, "Unexpected TEFSAVE format");

int rusttef_parse_save(const uint8_t *data, size_t len, uint32_t *kind,
                       tef_save_seg_t segments[TEF_SAVE_MAX_SEGS], uint32_t *skipped);

#endif
