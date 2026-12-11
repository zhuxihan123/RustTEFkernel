#include "internal/mod_core.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void legacy_loader_reset(void);
const char *legacy_loader_trace(void);

enum fault { NONE, RESERVE, COPY_PATH, PUBLISH };
static enum fault active;
static bool injected;
static unsigned path_copies;
static void *deferred[64];
static size_t free_count;
static size_t duplicate_frees;

static void track_free(void *address) {
    if (!address) return;
    if (active == NONE) {
        free(address);
        return;
    }
    // Keep the legacy manifest readable until the last attempted release.
    for (size_t i = 0; i < free_count; ++i) {
        if (address == deferred[i]) {
            ++duplicate_frees;
            return;
        }
    }
    if (free_count == sizeof(deferred) / sizeof(*deferred)) abort();
    deferred[free_count++] = address;
}

static char *copy_string(const char *text) {
    if (active == COPY_PATH && strstr(text, "/mod/efmod.test.town_npc") && ++path_copies == 2) {
        injected = true;
        return NULL;
    }
    return strdup(text);
}

static bool push_entry(tefstd_vector_t *list, const void *value) {
    if (active == PUBLISH && list == &g_mod_list && !injected) {
        injected = true;
        return false;
    }
    return tefstd_vector_push_back(list, value);
}

#ifdef RUSTTEF_KERNEL
static bool reserve_entry(tefstd_vector_t *list, size_t capacity) {
    if (active == RESERVE && list == &g_mod_list && !injected) {
        injected = true;
        return false;
    }
    return tefstd_vector_reserve(list, capacity);
}
#define tefstd_vector_reserve reserve_entry
#endif
#undef strdup
#define strdup copy_string
#define free track_free
#define tefstd_vector_push_back push_entry
#include "mod_core.c"
#undef tefstd_vector_push_back
#undef tefstd_vector_reserve
#undef strdup
#undef free

static bool exercise(enum fault failure, const char *name) {
    injected = false;
    duplicate_frees = path_copies = 0;
    legacy_loader_reset();
    active = failure;
    const int loaded = tefkernel_load_all_mods();
    const int initialized = tefkernel_init_all_mods();
    const int unloaded = tefkernel_cleanup_all_mods();
    active = NONE;
    while (free_count) free(deferred[--free_count]);

    const char *expected = failure == PUBLISH ?
        "load_mod efmod.test.town_npc\nunload_mod efmod.test.town_npc\n"
        "load_mod lzup.lua.creativemenu\ninit_mod lzup.lua.creativemenu\nunload_mod lzup.lua.creativemenu\n" :
        "load_mod lzup.lua.creativemenu\ninit_mod lzup.lua.creativemenu\nunload_mod lzup.lua.creativemenu\n";
    bool ok = injected && !duplicate_frees && loaded == 1 && initialized == 1 && unloaded == 1 &&
              !tefkernel_get_mod_count() && !strcmp(legacy_loader_trace(), expected);
    legacy_loader_reset();
    bool retried = tefkernel_load_all_mods() == 2 && tefkernel_init_all_mods() == 2 &&
                   tefkernel_cleanup_all_mods() == 2 && tefkernel_cleanup_all_mods() == 0;
    printf("%s: injected=%d duplicate_free_attempts=%zu rollback=%s retry=%s\n",
           name, injected, duplicate_frees, ok ? "ok" : "failed", retried ? "ok" : "failed");
    return ok && retried;
}

bool probe_registration_faults(void) {
    bool ok = true;
#ifdef RUSTTEF_KERNEL
    ok = exercise(RESERVE, "reserve");
#endif
    if (!exercise(COPY_PATH, "copy_path")) ok = false;
    if (!exercise(PUBLISH, "publish")) ok = false;
    return ok;
}
