#include "rusttef.h"
#include "internal/log.h"

#include <stdlib.h>
#include <string.h>

typedef struct {
    FILE *stream;
    tefstd_vector_t *mods;
} enabled_mod_reader_t;

static bool read_record(void *context, char *buffer, int capacity) {
    enabled_mod_reader_t *reader = context;
    return fgets(buffer, capacity, reader->stream) != NULL;
}

static bool append_id(void *context, const char *id) {
    enabled_mod_reader_t *reader = context;
    char *copy = strdup(id);
    if (!copy) {
        TEKLOG_WARN("Failed to allocate memory for mod id: %s", id);
        return false;
    }
    if (!tefstd_vector_push_back(reader->mods, &copy)) {
        free(copy);
        return false;
    }
    return true;
}

int rusttef_collect_enabled_mods(FILE *stream, tefstd_vector_t *mods) {
    enabled_mod_reader_t reader = { .stream = stream, .mods = mods };
    return rusttef_read_enabled_mods(&reader, read_record, append_id);
}
