#ifndef RUSTTEF_ITEMS_H
#define RUSTTEF_ITEMS_H

#include <stddef.h>
#include "terraria/content/item_manager.h"

_Static_assert(_Alignof(terraria_item_handle_t) == 8 &&
               offsetof(terraria_item_handle_t, parent_modloader_id) == 0 &&
               offsetof(terraria_item_handle_t, parent_id) == 8 &&
               offsetof(terraria_item_handle_t, internal_name) == 16 &&
               offsetof(terraria_item_handle_t, runtime_id) == 32, "Unexpected item handle layout");

bool rusttef_assign_item_ids(terraria_item_handle_t **items, size_t count, int base_id,
                             void (*sort)(terraria_item_handle_t **, size_t));
terraria_item_handle_t *rusttef_find_item(terraria_item_handle_t *const *items, size_t count,
                                         bool sorted, const char *loader, const char *mod,
                                         const char *name);

#endif
