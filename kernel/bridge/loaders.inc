#include "lifecycle.h"
#include "internal/module/module_core_imp.h"
#ifdef _WIN32
#include <windows.h>
static SRWLOCK lifecycle_lock = SRWLOCK_INIT;
#else
#include <pthread.h>
static pthread_mutex_t lifecycle_lock = PTHREAD_MUTEX_INITIALIZER;
#endif
static _Thread_local bool in_transition;

bool rusttef_enter_transition(void) {
    if (in_transition) return false;
#ifdef _WIN32
    AcquireSRWLockExclusive(&lifecycle_lock);
#else
    if (pthread_mutex_lock(&lifecycle_lock) != 0) return false;
#endif
    in_transition = true;
    return true;
}

void rusttef_leave_transition(void) {
    in_transition = false;
#ifdef _WIN32
    ReleaseSRWLockExclusive(&lifecycle_lock);
#else
    pthread_mutex_unlock(&lifecycle_lock);
#endif
}

void rusttef_free_loader(ml_handle_t *loader, bool initialized) {
    ml_entry_t *entry = loader->ml_entry;
    rusttef_forget_library(loader->handle);
    if (entry) {
        const ml_info_t *info = entry->info;
        if (initialized && info && info->plugin_dependencies) {
            for (int i = 0; i < info->plugin_dependencies_sizes; ++i) {
                const char *id = info->plugin_dependencies[i];
                if (!id || module_check_plugin_references(id)) continue;
                plugin_handle_t *plugin = tpf_get_plugin_by_id(id);
                if (plugin) tpf_cleanup_plugin(plugin);
            }
        }
        free((void *)entry->private_dir);
        free((void *)entry->logs_dir);
        free(entry);
    }
    memdl_close(loader->handle);
    free(loader);
}

ml_handle_t *rusttef_prepare_loader(void *library, tefpkg_t *package) {
    if (!g_ml_list_initialized) {
        g_ml_list_initialized = tefstd_vector_init(&g_ml_list, sizeof(ml_handle_t *));
        if (!g_ml_list_initialized) goto fail;
    }
    const ml_ops_t *(*create)(void) = memdl_sym(library, "ml_create");
    if (!create || !tpf_register_shared_plugin_library(library)) {
        TEKLOG_ERROR("Cannot bind ModLoader library %p", library);
        goto fail;
    }
    const ml_ops_t *ops = create();
    const ml_info_t *info = ops && ops->get_info ? ops->get_info() : NULL;
    if (!info || !info->pkg_id) {
        TEKLOG_ERROR("ModLoader library %p has no usable info", library);
        goto fail;
    }
    ml_handle_t *loader = calloc(1, sizeof(*loader));
    if (!loader) goto fail;
    loader->handle = library;
    ml_entry_t *entry = calloc(1, sizeof(*entry));
    loader->ml_entry = entry;
    if (entry) {
        entry->ops = (ml_ops_t *)ops;
        entry->info = (ml_info_t *)info;
        entry->pkg_handle = package;
        entry->private_dir = generate_private_dir(info->pkg_id);
        entry->logs_dir = generate_logs_dir(info->pkg_id);
        if (entry->private_dir && entry->logs_dir) return loader;
    }
    rusttef_free_loader(loader, false);
    return NULL;

fail:
    rusttef_forget_library(library);
    memdl_close(library);
    return NULL;
}

bool rusttef_publish_loader(ml_handle_t *loader) {
    loader->index = tefstd_vector_size(&g_ml_list);
    if (!tefstd_vector_push_back(&g_ml_list, &loader)) return false;
    TEKLOG_INFO("Registered modloader: pkg_id=%s, index=%zu, handle=%p",
                loader->ml_entry->info->pkg_id, loader->index, (void *)loader);
    return true;
}

void rusttef_detach_loader(size_t index) {
    tefstd_vector_erase(&g_ml_list, index, NULL);
    for (size_t i = index; i < tefstd_vector_size(&g_ml_list); ++i) {
        ml_handle_t **other = tefstd_vector_at(&g_ml_list, i);
        (*other)->index = i;
    }
}

bool tefkernel_load_ml(void *library, tefpkg_t *package, ml_handle_t **out) {
    ml_handle_t *loader = rusttef_load_loader(library, package);
    if (out) *out = loader;
    if (!loader) {
        TEKLOG_ERROR("Failed to initialize ModLoader");
        return false;
    }
    return true;
}

void tefkernel_cleanup_ml(ml_handle_t *loader) {
    if (loader) rusttef_cleanup_loaders(loader);
}

void tefkernel_cleanup_all_ml(void) {
    rusttef_cleanup_loaders(NULL);
}
