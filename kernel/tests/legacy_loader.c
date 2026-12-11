#include "modloader/modloader_core.h"

#include <stdio.h>
#include <string.h>

static char trace[1024];
static bool reject_loader;
static bool reject_first_mod;
static bool reject_init;

void legacy_loader_reset(void) {
    trace[0] = '\0';
}

void legacy_loader_fail_next_init(void) {
    reject_loader = true;
}

void legacy_loader_fail_next_mod(void) {
    reject_first_mod = true;
    reject_init = true;
}

const char *legacy_loader_trace(void) {
    return trace;
}

static ml_result_t record_event(const char *event, const char *mod_id) {
    const size_t used = strlen(trace);
    const size_t remaining = sizeof(trace) - used;
    const int written = snprintf(trace + used, remaining, "%s%s%s\n",
                                 event, mod_id ? " " : "", mod_id ? mod_id : "");
    return written >= 0 && (size_t)written < remaining ? ML_SUCCESS : ML_ERROR;
}

static const ml_info_t *get_info(void) {
    static const ml_info_t info = {
        .pkg_id = "rusttef.fixture.loader",
        .version_code = 1,
        .version = "1.0.0",
        .api_version = 1,
    };
    return &info;
}

static ml_result_t init_loader(ml_entry_t *entry) {
    if (!entry || !entry->info) return ML_ERROR_INVALID_PARAM;
    if (reject_loader) {
        reject_loader = false;
        record_event("reject_ml", NULL);
        return ML_ERROR;
    }
    return record_event("init_ml", NULL);
}

static ml_result_t cleanup_loader(ml_entry_t *entry) {
#ifdef RUSTTEF_KERNEL
    if (!entry || !entry->private_dir || !entry->logs_dir ||
        !strstr(entry->private_dir, "/modloader/private/rusttef.fixture.loader") ||
        !strstr(entry->logs_dir, "/modloader/logs/rusttef.fixture.loader")) {
        return record_event("invalid_cleanup_dirs", NULL);
    }
#endif
    return entry && entry->info ? record_event("cleanup_ml", NULL) : ML_ERROR_INVALID_PARAM;
}

static ml_result_t load_mod(mod_manifest_t *manifest) {
    ml_result_t recorded = record_event("load_mod", manifest->mod_id);
    if (reject_first_mod || strcmp(manifest->mod_id, "fixture.reject") == 0) {
        reject_first_mod = false;
        return ML_ERROR;
    }
    return recorded;
}

static ml_result_t init_mod(mod_manifest_t *manifest) {
    if (reject_init) {
        reject_init = false;
        record_event("reject_init", manifest->mod_id);
        return ML_ERROR;
    }
    return record_event("init_mod", manifest->mod_id);
}

static ml_result_t unload_mod(mod_manifest_t *manifest) {
    return record_event("unload_mod", manifest->mod_id);
}

const ml_ops_t *ml_create(void) {
    static const ml_ops_t ops = {
        .get_info = get_info,
        .init_ml = init_loader,
        .cleanup_ml = cleanup_loader,
        .load_mod = load_mod,
        .init_mod = init_mod,
        .unload_mod = unload_mod,
    };
    return &ops;
}
