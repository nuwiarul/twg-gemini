#ifndef TWG_BRIDGE_H
#define TWG_BRIDGE_H

#include <stdbool.h>

typedef void (*twg_pick_file_cb_t)(const char *slot_id, const char *title, const char *extensions_csv);
typedef void (*twg_keyboard_cb_t)(bool visible);
typedef void (*twg_orientation_cb_t)(void);

void twg_ios_main(void);
void twg_mobile_set_data_dir(const char *path);
void twg_mobile_register_file_picker(twg_pick_file_cb_t cb);
void twg_mobile_register_keyboard_handler(twg_keyboard_cb_t cb);
void twg_mobile_register_orientation_handler(twg_orientation_cb_t cb);
void twg_mobile_deliver_picked_file(const char *slot_id, const char *local_path);

#endif
