#include "internal/terraria/content/item_manager.h"
#include "internal/terraria/save/tef_save_format.h"
#include "patchlib/field.h"
#include <limits.h>
#include <string.h>

enum { FIRST_CUSTOM = 6000 };

void patchlib_field_get_value(patch_handle_t field, patch_handle_t instance, void *value) {
    (void)field;
    (void)instance;
    const short count = FIRST_CUSTOM;
    memcpy(value, &count, sizeof(count));
}

static terraria_item_handle_t item(const char *loader, const char *mod, const char *name) {
    return (terraria_item_handle_t){
        .parent_modloader_id = loader, .parent_id = mod, .internal_name = name, .runtime_id = -1,
    };
}

bool probe_items(void) {
    terraria_item_handle_t a = item("alpha", "one", "gem");
    terraria_item_handle_t b = item("alpha", "two", "gem");
    terraria_item_handle_t c = item("other", "one", "gem");
    terraria_item_handle_t late = item("alpha", "one", "amber");
    char same_loader[] = "alpha", same_mod[] = "one", same_name[] = "gem";
    terraria_item_handle_t duplicate = item(same_loader, same_mod, same_name);
    if (!tefstd_vector_init(&g_terraria_item_registry, sizeof(terraria_item_handle_t *)) ||
        !terraria_item_manager_register_item(&c) || !terraria_item_manager_register_item(&b) ||
        !terraria_item_manager_register_item(&a) || terraria_item_manager_register_item(&duplicate) ||
        terraria_item_manager_find_item("other", "one", "gem") != &c) return false;
#ifdef RUSTTEF_KERNEL
    if (terraria_item_manager_assign_ids(INT_MAX) || a.runtime_id != -1 || c.runtime_id != -1) return false;
#endif
    if (!terraria_item_manager_assign_ids(FIRST_CUSTOM) || a.runtime_id != FIRST_CUSTOM ||
        b.runtime_id != FIRST_CUSTOM + 1 || c.runtime_id != FIRST_CUSTOM + 2 ||
        terraria_item_manager_get_item(b.runtime_id) != &b ||
        terraria_item_manager_get_item(FIRST_CUSTOM - 1) ||
        terraria_item_manager_find_item(same_loader, same_mod, same_name) != &a ||
        terraria_item_manager_find_item(same_loader, NULL, same_name) ||
        terraria_item_manager_find_item("alpha", "two", "gem") != &b ||
        terraria_item_manager_find_item("alpha", "missing", "gem") ||
        !terraria_item_manager_register_item(&late) || late.runtime_id != -1 ||
        terraria_item_manager_find_item("alpha", "one", "amber") != &late) return false;
    if (!terraria_item_manager_unregister_item(&b) || late.runtime_id != FIRST_CUSTOM ||
        a.runtime_id != FIRST_CUSTOM + 1 || terraria_item_manager_find_item("alpha", "two", "gem") ||
        !terraria_item_manager_unregister_item_by_id(a.runtime_id) ||
        terraria_item_manager_get_item(FIRST_CUSTOM + 1) != &c ||
        terraria_item_manager_get_item(FIRST_CUSTOM + 2) ||
        terraria_item_manager_find_item("alpha", "one", "gem")) return false;
    terraria_item_manager_destroy();
    puts("Item registration, stable identity, late registration and ID reassignment passed");
    return true;
}

static bool save_path(char *path, size_t cap, const char *directory, const char *name) {
    int n = snprintf(path, cap, "%s/%s.tef", directory, name);
    return n >= 0 && (size_t)n < cap;
}

static bool write_variant(const char *directory, const char *name, const uint8_t *data, size_t size) {
    char path[1024];
    if (!save_path(path, sizeof(path), directory, name)) return false;
    FILE *out = fopen(path, "wb");
    if (!out) return false;
    bool complete = fwrite(data, 1, size, out) == size;
    return fclose(out) == 0 && complete;
}

bool make_save_fixtures(const char *directory) {
    char path[1024];
    const uint8_t metadata[] = {1, 2, 3};
    const uint8_t unknown[] = {5, 6, 7, 8};
    const tef_save_seg_out_t segments[] = {
        {TEF_SAVE_SEG_META, metadata, sizeof(metadata)}, {0xf1, unknown, sizeof(unknown)},
    };
    if (!save_path(path, sizeof(path), directory, "player") ||
        !tef_save_file_write(path, TEF_SAVE_KIND_PLAYER, segments, 2) ||
        !save_path(path, sizeof(path), directory, "world") ||
        !tef_save_file_write(path, TEF_SAVE_KIND_WORLD, segments, 2)) return false;
    uint8_t data[79];
    FILE *in = fopen(path, "rb");
    if (!in) return false;
    size_t got = fread(data, 1, sizeof(data), in);
    if (fclose(in) != 0 || got != sizeof(data)) return false;
    if (!write_variant(directory, "truncated", data, got - 1)) return false;
    data[64] ^= 1;
    if (!write_variant(directory, "bad-segment", data, got)) return false;
    data[64] ^= 1;
    data[28] ^= 1;
    if (!write_variant(directory, "bad-header", data, got)) return false;
    data[28] ^= 1;
    memset(data + 56, 0xff, 4);
    return write_variant(directory, "bad-offset", data, got);
}

bool probe_saves(const char *directory) {
    const char *names[] = {"player", "world", "bad-segment", "truncated", "bad-header", "bad-offset"};
    for (unsigned i = 0; i < sizeof(names) / sizeof(*names); ++i) {
        char path[1024];
        if (!save_path(path, sizeof(path), directory, names[i])) return false;
        tef_save_file_t file;
        bool opened = tef_save_file_open(path, &file);
        if (opened != (i < 3)) return false;
        if (!opened) continue;
        const tef_save_rd_t second = tef_save_file_seg(&file, 1);
        bool matches = file.kind == (i == 0 ? TEF_SAVE_KIND_PLAYER : TEF_SAVE_KIND_WORLD) &&
                       file.seg_count == 2 && file.len == 79 && file.data[file.len] == 0 &&
                       file.segs[0].len == (i == 2 ? 0 : 7) && file.segs[0].off == 64 &&
                       file.segs[1].id == 0xf1 && second.off == 71 && second.len == 79 &&
                       !memcmp(second.base + second.off, "\x05\x06\x07\x08", 4);
        tef_save_file_close(&file);
        if (!matches || file.data || file.len) return false;
    }
    puts("Six TEFSAVE fixtures matched including segment recovery and invalid files");
    return true;
}
