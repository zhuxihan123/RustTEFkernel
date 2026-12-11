#ifndef RUSTTEF_LIFECYCLE_H
#define RUSTTEF_LIFECYCLE_H

#include "internal/mod_core.h"

#pragma GCC visibility push(hidden)

ml_handle_t *rusttef_load_loader(void *library, tefpkg_t *package);
void rusttef_cleanup_loaders(ml_handle_t *owner);
void rusttef_start_loaders(void);
void rusttef_reload_loaders(void);
int rusttef_load_mods(void);
int rusttef_init_mods(void);
int rusttef_cleanup_mods(void);

bool rusttef_enter_transition(void);
void rusttef_leave_transition(void);
ml_handle_t *rusttef_prepare_loader(void *library, tefpkg_t *package);
bool rusttef_publish_loader(ml_handle_t *loader);
void rusttef_detach_loader(size_t index);
void rusttef_free_loader(ml_handle_t *loader, bool initialized);
void rusttef_forget_library(void *library);

bool rusttef_init_mod_list(void);
tefstd_vector_t rusttef_enabled_ids(ml_handle_t *loader);
void rusttef_release_ids(tefstd_vector_t *ids);
mod_handle_t *rusttef_prepare_mod(ml_handle_t *owner, const char *id);
bool rusttef_publish_mod(mod_handle_t *mod);
void rusttef_detach_mod(size_t index);
void rusttef_free_mod(mod_handle_t *mod);

#pragma GCC visibility pop
#endif
