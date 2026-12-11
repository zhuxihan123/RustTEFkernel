// Run in a separate process for each pair of Android libraries. The original
// Loader's init_ml requires a live game. Only inspect its SDK table here.
#include "modloader/modloader_core.h"
#include "internal/terraria/content/item_manager.h"
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static void *resolve(void *library, const char *name) {
    void *address = dlsym(library, name);
    if (!address) {
        fprintf(stderr, "Error resolving %s: %s\n", name, dlerror());
        exit(2);
    }
    return address;
}

static long long now_ns(void) {
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return (long long)time.tv_sec * 1000000000 + time.tv_nsec;
}

static bool inspect_slots(void *kernel, void *loader, const char *path) {
    FILE *list = fopen(path, "r");
    if (!list) return false;
    char name[256];
    int bound = 0, total = 0;
    while (fscanf(list, "%255s", name) == 1) {
        void **slot = resolve(loader, name);
        void *function = resolve(kernel, name);
        if (*slot == function) ++bound;
        else printf("unbound=%s\n", name);
        ++total;
    }
    bool complete = !ferror(list) && total > 0;
    fclose(list);
    printf("matched=%d total=%d\n", bound, total);
    return complete;
}

static bool check_item_registry(void *kernel, void *loader) {
    bool (*init)(tefstd_vector_t *, size_t) = resolve(kernel, "tefstd_vector_init");
    tefstd_vector_t *table = resolve(kernel, "g_terraria_item_registry");
    bool (**register_item)(terraria_item_handle_t *) = resolve(loader, "terraria_item_manager_register_item");
    bool (*assign)(int) = resolve(kernel, "terraria_item_manager_assign_ids");
    terraria_item_handle_t *(*find)(const char *, const char *, const char *) =
        resolve(kernel, "terraria_item_manager_find_item");
    void (*destroy)(void) = resolve(kernel, "terraria_item_manager_destroy");
    if (*register_item != resolve(kernel, "terraria_item_manager_register_item")) return false;

    enum { COUNT = 1024, LOOKUPS = 8192, FIRST_ID = 6000 };
    static terraria_item_handle_t items[COUNT];
    static char names[COUNT][32], loaders[COUNT][32], mods[COUNT][32];
    for (int i = 0; i < COUNT; ++i) {
        // Separate addresses prevent equal string literals from hiding lookup costs.
        snprintf(names[i], sizeof(names[i]), "sample_%04d", i);
        strcpy(loaders[i], "lzup333.lualoader");
        strcpy(mods[i], "probe.test");
        items[i].parent_modloader_id = loaders[i];
        items[i].parent_id = mods[i];
        items[i].internal_name = names[i];
    }
    for (int pass = 0; pass < 6; ++pass) {
        if (!init(table, sizeof(terraria_item_handle_t *))) return false;
        long long start = now_ns();
        for (int i = COUNT; i-- > 0;) {
            if (!(*register_item)(&items[i])) return false;
        }
        if (!assign(FIRST_ID)) return false;
        long long middle = now_ns();
        for (int i = 0; i < LOOKUPS; ++i) {
            int index = (i * 53 + 17) % COUNT;
            terraria_item_handle_t *item = find("lzup333.lualoader", "probe.test", names[index]);
            if (item != &items[index] || item->runtime_id != FIRST_ID + index) return false;
        }
        long long end = now_ns();
        printf("pass=%d register_ns=%lld find_ns=%lld\n", pass, middle - start, end - middle);
        destroy();
    }
    return true;
}

int main(int argc, char **argv) {
    const bool bindings_only = argc == 5 && strcmp(argv[4], "--bindings-only") == 0;
    if (argc != 4 && !bindings_only) {
        fputs("Usage: loader-binary-probe <kernel.so> <loader.so> <shared-symbols.txt> [--bindings-only]\n", stderr);
        return 2;
    }
    void *kernel = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!kernel) {
        fprintf(stderr, "Kernel: %s\n", dlerror());
        return 2;
    }
    void *loader = dlopen(argv[2], RTLD_NOW | RTLD_LOCAL);
    if (!loader) {
        fprintf(stderr, "Loader: %s\n", dlerror());
        return 2;
    }
    void (*init)(void) = resolve(kernel, "tpf_init_libtefkernel");
    bool (*bind_loader)(void *) = resolve(kernel, "tpf_register_shared_plugin_library");
    init();
    if (!bind_loader(loader)) return 1;
    const ml_ops_t *(*create)(void) = resolve(loader, "ml_create");
    const ml_ops_t *ops = create();
    if (!ops || !ops->get_info || !ops->load_mod || !ops->unload_mod ||
        !ops->init_mod || !ops->init_ml || !ops->cleanup_ml) return 1;
    const ml_info_t *info = ops->get_info();
    if (!info || !info->pkg_id || !info->version) return 1;
    printf("pkg=%s version=%s code=%d api=%d reload=%d\n", info->pkg_id, info->version,
           info->version_code, info->api_version, !!ops->reload_mod);
    if (!inspect_slots(kernel, loader, argv[3])) return 1;
    // A separately released kernel may use a different item handle layout.
    if (bindings_only) return 0;
    return check_item_registry(kernel, loader) ? 0 : 1;
}
