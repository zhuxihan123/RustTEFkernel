#include "lifecycle.h"
#include <stdint.h>

bool rusttef_init_mod_list(void) {
    if (!g_mod_list_initialized) {
        g_mod_list_initialized = tefstd_vector_init(&g_mod_list, sizeof(mod_handle_t *));
    }
    return g_mod_list_initialized;
}

tefstd_vector_t rusttef_enabled_ids(ml_handle_t *loader) {
    tefstd_vector_t ids = {0};
    tefkernel_get_enabled_mods_for_ml(loader->ml_entry->info->pkg_id, &ids);
    return ids;
}

void rusttef_release_ids(tefstd_vector_t *ids) {
    for (size_t i = 0; i < tefstd_vector_size(ids); ++i) {
        char **id = tefstd_vector_at(ids, i);
        free(*id);
    }
    tefstd_vector_destroy(ids);
}

mod_handle_t *rusttef_prepare_mod(ml_handle_t *owner, const char *id) {
    const size_t capacity = tefstd_vector_capacity(&g_mod_list);
    if (tefstd_vector_size(&g_mod_list) == capacity) {
        if (capacity > SIZE_MAX / sizeof(mod_handle_t *) / 2 ||
            !tefstd_vector_reserve(&g_mod_list, capacity ? 2 * capacity : 32)) {
            TEKLOG_ERROR("Could not reserve a slot for mod %s", id);
            return NULL;
        }
    }

    char path[1024];
    snprintf(path, sizeof(path), "%s/mods/%s/mod/%s", tefkernel_working_dir,
             owner->ml_entry->info->pkg_id, id);
    mod_handle_t *mod = calloc(1, sizeof(*mod));
    if (!mod) return NULL;
    mod->owner_ml = owner;
    mod->manifest = create_mod_manifest(path, id, owner);
    mod->mod_id = strdup(id);
    mod->mod_path = strdup(path);
    if (!mod->manifest || !mod->mod_id || !mod->mod_path) {
        free_mod_handle(mod);
        return NULL;
    }
    return mod;
}

bool rusttef_publish_mod(mod_handle_t *mod) {
    mod->load_time = time(NULL);
    return tefstd_vector_push_back(&g_mod_list, &mod);
}

void rusttef_detach_mod(size_t index) {
    tefstd_vector_erase(&g_mod_list, index, NULL);
}

void rusttef_free_mod(mod_handle_t *mod) {
    free_mod_handle(mod);
}

int tefkernel_load_all_mods(void) {
    return rusttef_load_mods();
}

int tefkernel_init_all_mods(void) {
    return rusttef_init_mods();
}

int tefkernel_cleanup_all_mods(void) {
    return rusttef_cleanup_mods();
}
