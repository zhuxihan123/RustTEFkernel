#ifndef RUSTTEF_BRIDGE_H
#define RUSTTEF_BRIDGE_H

#include <stdbool.h>
#include <stdio.h>

#include "tefstd/vector.h"

typedef bool (*rusttef_read_record_t)(void *context, char *buffer, int capacity);
typedef bool (*rusttef_append_id_t)(void *context, const char *id);

/* The returned build ID is static. Callbacks borrow their buffers for one call. */
const char *rusttef_kernel_build_id(void);
int rusttef_read_enabled_mods(void *context, rusttef_read_record_t read_record,
                              rusttef_append_id_t append_id);

int rusttef_collect_enabled_mods(FILE *stream, tefstd_vector_t *mods);

#endif
