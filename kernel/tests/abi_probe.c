#include "internal/log.h"
#include "internal/mod_core.h"
#include "internal/modloader/modloader_core_imp.h"
#include "internal/module/module_core_imp.h"
#include "internal/runtime.h"
#include "internal/tefplugin/tef_core_imp.h"
#include "memdl/memdl.h"
#ifdef RUSTTEF_KERNEL
#include "rusttef.h"
#include "lifecycle.h"
#endif

#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <direct.h>
#include <windows.h>
#else
#include <sys/stat.h>
#endif

_Static_assert(sizeof(void *) == 8, "The probe targets a 64-bit ABI");
_Static_assert(sizeof(ml_result_t) == 4, "Unexpected Loader result ABI");
_Static_assert(sizeof(mod_manifest_t) == 32, "Unexpected Mod manifest layout");
_Static_assert(sizeof(ml_entry_t) == 40, "Unexpected Loader entry layout");
_Static_assert(sizeof(ml_ops_t) == 64, "Unexpected Loader callback table size");
_Static_assert(offsetof(ml_ops_t, init_ml) == 40, "Unexpected init_ml slot");
_Static_assert(offsetof(ml_ops_t, cleanup_ml) == 48, "Unexpected cleanup_ml slot");
_Static_assert(offsetof(ml_ops_t, load_mod) == 0 && offsetof(ml_ops_t, unload_mod) == 8 &&
               offsetof(ml_ops_t, reload_mod) == 16 && offsetof(ml_ops_t, init_mod) == 24,
               "Unexpected Mod callback offsets");
_Static_assert(sizeof(ml_handle_t) == 24 && offsetof(ml_handle_t, ml_entry) == 8 &&
               offsetof(ml_handle_t, index) == 16 && offsetof(ml_entry_t, ops) == 8,
               "Unexpected Loader handle ABI");
_Static_assert(sizeof(mod_handle_t) == 48 && _Alignof(mod_handle_t) == 8 &&
               offsetof(mod_handle_t, manifest) == 16 && offsetof(mod_handle_t, owner_ml) == 24 &&
               offsetof(mod_handle_t, state) == 32 && offsetof(mod_handle_t, load_time) == 40,
               "Unexpected Mod handle ABI");
_Static_assert(sizeof(tefstd_vector_t) == 32 && offsetof(tefstd_vector_t, size) == 8 &&
               offsetof(tefstd_vector_t, elem_size) == 24, "Unexpected vector ABI");
_Static_assert(ML_SUCCESS == 0 && MOD_STATE_UNLOADED == 0 && MOD_STATE_LOADED == 1 &&
               MOD_STATE_INITIALIZED == 2 && MOD_STATE_ERROR == 3, "Unexpected state code");

char *tefkernel_working_dir;
const char *legacy_loader_trace(void);
void legacy_loader_reset(void);
void legacy_loader_fail_next_init(void);
void legacy_loader_fail_next_mod(void);
bool probe_registration_faults(void);
bool probe_items(void);
bool make_save_fixtures(const char *directory);
bool probe_saves(const char *directory);
tefstd_vector_t g_module_list;
bool g_module_list_initialized;
static unsigned libraries_closed;
static unsigned packages_closed;
static unsigned modules_cleaned;
static char sparse_library;
static char invalid_library;
static char second_library;
static unsigned reloads;
static bool reentered;

#if defined(_WIN32) && defined(RUSTTEF_KERNEL)
static HANDLE callback_entered, release_callback, cleanup_started;
#endif

static ml_result_t sparse_reload(mod_manifest_t *manifest) {
    if (!manifest || manifest->mod_id || manifest->path || manifest->logs_dir || manifest->private_dir) {
        return ML_ERROR;
    }
    ++reloads;
    reentered = tefkernel_cleanup_all_mods() != 0;
#if defined(_WIN32) && defined(RUSTTEF_KERNEL)
    if (callback_entered) {
        SetEvent(callback_entered);
        if (WaitForSingleObject(release_callback, 5000) != WAIT_OBJECT_0) return ML_ERROR;
    }
#endif
    return ML_SUCCESS;
}

static const ml_ops_t *sparse_create(void) {
    static ml_ops_t ops;
    ops.get_info = ml_create()->get_info;
    ops.load_mod = ml_create()->load_mod;
    ops.unload_mod = ml_create()->unload_mod;
    ops.reload_mod = sparse_reload;
    return &ops;
}

/* The real runtime and Loader dispatcher are linked into this test.
 * Discovery is limited to the fixture linked into this executable. */
void *memdl_sym(memdl_handle_t handle, const char *symbol) {
    if (!handle || handle == &invalid_library || strcmp(symbol, "ml_create") != 0) return NULL;
    return handle == &sparse_library ? (void *)sparse_create : (void *)ml_create;
}

#ifdef RUSTTEF_KERNEL
static void *registered[4];
static bool closed_while_registered;

void rusttef_forget_library(void *library) {
    for (size_t i = 0; i < 4; ++i) {
        if (registered[i] == library) registered[i] = NULL;
    }
}

bool module_check_plugin_references(const char *id) {
    (void)id;
    return false;
}
#endif

int memdl_close(memdl_handle_t handle) {
#ifdef RUSTTEF_KERNEL
    for (size_t i = 0; i < 4; ++i) {
        if (registered[i] == handle) closed_while_registered = true;
    }
#endif
    if (handle) ++libraries_closed;
    return 0;
}

const char *memdl_error(void) {
    return "fixture symbol missing";
}

bool tpf_register_shared_plugin_library(void *handle) {
#ifdef RUSTTEF_KERNEL
    for (size_t i = 0; i < 4; ++i) {
        if (!registered[i]) {
            registered[i] = handle;
            return true;
        }
    }
    return false;
#else
    return handle != NULL;
#endif
}

plugin_handle_t *tpf_get_plugin_by_id(const char *pkg_id) {
    (void)pkg_id;
    return NULL;
}

bool tpf_cleanup_plugin(plugin_handle_t *plugin) {
    (void)plugin;
    return true;
}

void tefpkg_close(tefpkg_t *package) {
    if (package) ++packages_closed;
}

bool tefkernel_initialize_all_modules(void) {
    return true;
}

/* Some linkers require these symbols even though this probe only calls
 * tefkernel_start. A call into package discovery must fail the probe. */
void tpf_init_libtefkernel(void) {
    abort();
}

bool tpf_initialize_all_plugins(void) {
    abort();
}

bool tpf_load_plugin(void *handle, plugin_handle_t **plugin) {
    (void)handle;
    (void)plugin;
    abort();
}

bool tefkernel_load_module(void *handle, tefpkg_t *package, module_handle_t **module) {
    (void)handle;
    (void)package;
    (void)module;
    abort();
}

void tefkernel_cleanup_all_modules(void) {
    ++modules_cleaned;
}

void tefkernel_hot_reload_all_modules(void) {
}

memdl_handle_t memdl_open(const void *data, size_t size, int flags) {
    (void)data;
    (void)size;
    (void)flags;
    abort();
}

tefpkg_result_t tefpkg_open_readonly(const char *filename, tefpkg_t **package) {
    (void)filename;
    (void)package;
    abort();
}

tefpkg_result_t tefpkg_extract_entry_to_memory(const tefpkg_t *package, uint32_t index,
                                             uint8_t **data, uint32_t *size) {
    (void)package;
    (void)index;
    (void)data;
    (void)size;
    abort();
}

void tefkernel_log_write(tefkernel_log_level_t level, const char *format, ...) {
    (void)level;
    (void)format;
}

static bool create_dir(const char *path) {
#ifdef _WIN32
    return _mkdir(path) == 0;
#else
    return mkdir(path, 0700) == 0;
#endif
}

static bool write_list(const char *loader, const char *input, size_t length) {
    char dir[768];
    char path[1024];
    int dir_length = snprintf(dir, sizeof(dir), "%s/mods/%s", tefkernel_working_dir, loader);
    if (dir_length < 0 || (size_t)dir_length >= sizeof(dir) || !create_dir(dir)) {
        return false;
    }
    int path_length = snprintf(path, sizeof(path), "%s/enables.txt", dir);
    if (path_length < 0 || (size_t)path_length >= sizeof(path)) {
        return false;
    }

    FILE *file = fopen(path, "wb");
    if (!file) {
        return false;
    }
    bool written = fwrite(input, 1, length, file) == length;
    return fclose(file) == 0 && written;
}

static bool check_list(const char *loader, const char *const *expected, size_t length) {
    tefstd_vector_t actual = {0};
    const int count = tefkernel_get_enabled_mods_for_ml(loader, &actual);
    const size_t stored = tefstd_vector_size(&actual);
    bool matches = count >= 0 && (size_t)count == length && stored == length;
    for (size_t i = 0; i < stored; i++) {
        char **entry = tefstd_vector_at(&actual, i);
        if (i < length && strcmp(*entry, expected[i]) != 0) {
            matches = false;
        }
        free(*entry);
    }
    tefstd_vector_destroy(&actual);
    if (!matches) {
        fprintf(stderr, "Enabled Mod list mismatch for %s (count %d)\n", loader, count);
    }
    return matches;
}

static bool check_lists(void) {
    const char mixed[] =
        "# comment\r\n; also comment\n\n"
        "lzup.lua.creativemenu\r\n"
        "efmod.test.town_npc\n"
        "lzup.lua.creativemenu\n"
        "  preserved  \n"
        "legacy\xff\0ignored\n"
        "no-newline";
    const char *const mixed_ids[] = {
        "lzup.lua.creativemenu", "efmod.test.town_npc", "lzup.lua.creativemenu",
        "  preserved  ", "legacy\xff", "no-newline",
    };

    char long_input[301];
    char long_first[256] = {0};
    char long_second[46] = {0};
    memset(long_input, 'x', 300);
    long_input[300] = '\n';
    memset(long_first, 'x', 255);
    memset(long_second, 'x', 45);
    const char *const long_ids[] = {long_first, long_second};

    if (!write_list("mixed", mixed, sizeof(mixed) - 1) ||
        !write_list("empty", "", 0) ||
        !write_list("long", long_input, sizeof(long_input))) {
        fputs("Could not write enabled-list fixtures\n", stderr);
        return false;
    }
    return check_list("mixed", mixed_ids, sizeof(mixed_ids) / sizeof(*mixed_ids)) &&
           check_list("empty", NULL, 0) &&
           check_list("missing", NULL, 0) &&
           check_list("long", long_ids, sizeof(long_ids) / sizeof(*long_ids)) &&
           tefkernel_get_enabled_mods_for_ml(NULL, NULL) == -1;
}

static bool check_loader(void) {
    const char enabled[] = "efmod.test.town_npc\nfixture.reject\nlzup.lua.creativemenu\n";
    const char expected[] =
        "init_ml\n"
        "load_mod efmod.test.town_npc\n"
        "load_mod fixture.reject\n"
        "load_mod lzup.lua.creativemenu\n"
        "init_ml\n"
        "init_mod efmod.test.town_npc\n"
        "init_mod lzup.lua.creativemenu\n"
        "unload_mod lzup.lua.creativemenu\n"
        "unload_mod efmod.test.town_npc\n"
        "cleanup_ml\n";
    static char fixture_handle;
    if (ml_create()->reload_mod ||
        !write_list("rusttef.fixture.loader", enabled, sizeof(enabled) - 1) ||
        !tefkernel_load_ml(&fixture_handle, NULL, NULL)) {
        fputs("Could not initialize Loader fixture\n", stderr);
        return false;
    }
    const int loaded = tefkernel_load_all_mods();
    tefkernel_start();
    const int unloaded = tefkernel_cleanup_all_mods();
    tefkernel_cleanup_all_ml();
    const char *trace = legacy_loader_trace();
    fputs(trace, stdout);
    return loaded == 2 && unloaded == 2 && strcmp(trace, expected) == 0;
}

static bool check_retry(void) {
    legacy_loader_reset();
    const unsigned before = libraries_closed;
    ml_handle_t *loader = NULL;
    legacy_loader_fail_next_init();
    if (tefkernel_load_ml(&second_library, NULL, &loader) || loader || tefkernel_get_ml_count() ||
        libraries_closed != before + 1 || !tefkernel_load_ml(&second_library, NULL, &loader) ||
        !loader || loader->index || tefkernel_get_ml_count() != 1) return false;

    legacy_loader_fail_next_mod();
    if (tefkernel_load_all_mods() != 1 || tefkernel_init_all_mods() != 0 ||
        tefkernel_init_all_mods() != 0 || tefkernel_get_mod_count() != 1) return false;
    mod_handle_t *failed = tefkernel_get_mod_by_index(0);
    if (!failed || failed->state != MOD_STATE_ERROR || failed->owner_ml != loader ||
        strcmp(failed->mod_id, "lzup.lua.creativemenu")) return false;

    if (tefkernel_load_all_mods() != 2 || tefkernel_init_all_mods() != 2 ||
        tefkernel_init_all_mods() || tefkernel_cleanup_all_mods() != 2 ||
        tefkernel_cleanup_all_mods()) return false;
    tefkernel_cleanup_all_ml();
    tefkernel_cleanup_all_ml();
    const char *trace = legacy_loader_trace();
    fputs(trace, stdout);
    return libraries_closed == before + 2 && !tefkernel_get_ml_count() &&
           !strcmp(trace, "reject_ml\ninit_ml\n"
                   "load_mod efmod.test.town_npc\nload_mod fixture.reject\nload_mod lzup.lua.creativemenu\n"
                   "reject_init lzup.lua.creativemenu\nunload_mod lzup.lua.creativemenu\n"
                   "load_mod efmod.test.town_npc\nload_mod fixture.reject\nload_mod lzup.lua.creativemenu\n"
                   "init_mod efmod.test.town_npc\ninit_mod lzup.lua.creativemenu\n"
                   "unload_mod lzup.lua.creativemenu\nunload_mod efmod.test.town_npc\ncleanup_ml\n");
}

#ifdef RUSTTEF_KERNEL
#ifdef _WIN32
static DWORD WINAPI run_reload(void *unused) {
    (void)unused;
    tefkernel_hot_reload();
    return 0;
}

static DWORD WINAPI run_cleanup(void *unused) {
    (void)unused;
    SetEvent(cleanup_started);
    tefkernel_cleanup_all_ml();
    return 0;
}

static bool check_concurrent_cleanup(void) {
    legacy_loader_reset();
    if (!tefkernel_load_ml(&sparse_library, NULL, NULL) || tefkernel_load_all_mods() != 2) return false;
    callback_entered = CreateEventW(NULL, TRUE, FALSE, NULL);
    release_callback = CreateEventW(NULL, TRUE, FALSE, NULL);
    cleanup_started = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!callback_entered || !release_callback || !cleanup_started) return false;
    HANDLE reload = CreateThread(NULL, 0, run_reload, NULL, 0, NULL);
    if (!reload || WaitForSingleObject(callback_entered, 5000) != WAIT_OBJECT_0) return false;
    HANDLE cleanup = CreateThread(NULL, 0, run_cleanup, NULL, 0, NULL);
    if (!cleanup || WaitForSingleObject(cleanup_started, 5000) != WAIT_OBJECT_0) return false;
    bool waited = WaitForSingleObject(cleanup, 50) == WAIT_TIMEOUT;
    SetEvent(release_callback);
    if (WaitForSingleObject(reload, 5000) != WAIT_OBJECT_0 ||
        WaitForSingleObject(cleanup, 5000) != WAIT_OBJECT_0) return false;
    CloseHandle(reload);
    CloseHandle(cleanup);
    CloseHandle(callback_entered);
    CloseHandle(release_callback);
    CloseHandle(cleanup_started);
    callback_entered = NULL;
    return waited && !reentered && !tefkernel_get_ml_count() && !tefkernel_get_mod_count();
}
#endif

static bool check_owner_cleanup(void) {
    legacy_loader_reset();
    const unsigned before = libraries_closed;
    static char borrowed_package;
    ml_handle_t *a = NULL;
    ml_handle_t *b = NULL;
    if (tefkernel_load_ml(&invalid_library, NULL, NULL) || tefkernel_get_ml_count() ||
        !tefkernel_load_ml(&second_library, (tefpkg_t *)&borrowed_package, &a) ||
        !tefkernel_load_ml(&sparse_library, NULL, &b) || tefkernel_load_all_mods() != 4 ||
        tefkernel_init_all_mods() != 4 || tefkernel_init_all_mods() != 0) return false;
    tefkernel_hot_reload();
    if (reloads != 1 || reentered || tefkernel_get_mod_count() != 4) return false;
    legacy_loader_reset();
    tefkernel_cleanup_ml(a);
    if (tefkernel_get_mod_count() != 2 || tefkernel_get_ml_count() != 1 || b->index != 0 ||
        tefkernel_get_ml_by_index(0) != b || tefkernel_get_mod_by_index(0)->owner_ml != b ||
        tefkernel_get_mod_by_index(1)->owner_ml != b || strcmp(legacy_loader_trace(), "cleanup_ml\n")) {
        return false;
    }
    tefkernel_cleanup();
    return modules_cleaned == 1 && !tefkernel_get_mod_count() && !tefkernel_get_ml_count() &&
           libraries_closed == before + 3 && !closed_while_registered && !packages_closed &&
           !strcmp(legacy_loader_trace(), "cleanup_ml\nunload_mod lzup.lua.creativemenu\n"
                                         "unload_mod efmod.test.town_npc\n");
}
#endif

static bool check_faults(void) {
    const char enabled[] = "efmod.test.town_npc\nlzup.lua.creativemenu\n";
    if (!write_list("rusttef.fixture.loader", enabled, sizeof(enabled) - 1) ||
        !tefkernel_load_ml(&second_library, NULL, NULL)) return false;
    bool ok = probe_registration_faults();
    tefkernel_cleanup_all_ml();
#ifdef RUSTTEF_KERNEL
    if (!check_owner_cleanup()) {
        fputs("Owner-specific cleanup, reload or resource lifetime mismatch\n", stderr);
        return false;
    }
    puts("Per-Loader cleanup, nullable callbacks, reentry and runtime shutdown passed");
#ifdef _WIN32
    if (!check_concurrent_cleanup()) return false;
    puts("Concurrent cleanup waited for the running reload callback");
#endif
#endif
    return ok;
}

int main(int argc, char **argv) {
    const bool faults = argc == 3 && !strcmp(argv[2], "--faults");
    const bool reference = argc == 4 && !strcmp(argv[2], "--read-saves");
    if (argc != 2 && !faults && !reference) {
        fputs("Usage: abi-probe <empty scratch directory> [--faults | --read-saves <directory>]\n", stderr);
        return 2;
    }
    tefkernel_working_dir = argv[1];
    char mods[768];
    int length = snprintf(mods, sizeof(mods), "%s/mods", tefkernel_working_dir);
    if (length < 0 || (size_t)length >= sizeof(mods) || !create_dir(mods)) {
        fprintf(stderr, "Could not create fixture directory under %s\n", tefkernel_working_dir);
        return 2;
    }
#ifdef RUSTTEF_KERNEL
    const char prefix[] = "RustTEFkernel ";
    if (strncmp(rusttef_kernel_build_id(), prefix, sizeof(prefix) - 1) != 0 ||
        rusttef_read_enabled_mods(NULL, NULL, NULL) != -1) {
        fputs("RustTEFkernel bridge ABI check failed\n", stderr);
        return 1;
    }
#endif
    if (faults) return check_faults() ? 0 : 1;
    if (!probe_items() || (!reference && !make_save_fixtures(argv[1])) ||
        !probe_saves(reference ? argv[3] : argv[1])) {
        fputs("Item or save fixture mismatch\n", stderr);
        return 1;
    }
    if (!check_lists() || !check_loader() || !check_retry()) {
        fputs("Legacy compatibility check failed\n", stderr);
        return 1;
    }
    puts("Enabled Mod list and legacy Loader callbacks matched");
    return 0;
}
