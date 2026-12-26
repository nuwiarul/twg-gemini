#ifndef TWG_BRIDGE_H
#define TWG_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t width;
    uint32_t height;
    float fps;
    double duration_sec;
    bool has_audio;
    bool ok;
} TwgNativeVideoProbe;

typedef void (*twg_pick_file_cb_t)(const char *slot_id, const char *title, const char *extensions_csv);
typedef void (*twg_keyboard_cb_t)(bool visible);
typedef void (*twg_orientation_cb_t)(void);
typedef void (*twg_set_clipboard_cb_t)(const char *text);
typedef void (*twg_request_clipboard_cb_t)(void);
typedef void (*twg_bytes_sink_cb_t)(void *user_data, const uint8_t *data, size_t len);
typedef bool (*twg_video_probe_cb_t)(const char *path, TwgNativeVideoProbe *out_probe);
typedef uint64_t (*twg_video_open_cb_t)(const char *path, uint32_t out_w, uint32_t out_h, double start_sec);
typedef int32_t (*twg_video_read_frame_cb_t)(uint64_t handle, uint8_t *dst_rgba, size_t dst_len, double *out_pts_sec);
typedef void (*twg_video_close_cb_t)(uint64_t handle);
typedef bool (*twg_audio_extract_pcm_cb_t)(const char *path, double start_sec, twg_bytes_sink_cb_t sink_cb, void *user_data);

void twg_ios_main(void);
void twg_mobile_set_data_dir(const char *path);
void twg_mobile_set_keyboard_inset(float logical_height);
void twg_mobile_register_file_picker(twg_pick_file_cb_t cb);
void twg_mobile_register_keyboard_handler(twg_keyboard_cb_t cb);
void twg_mobile_register_orientation_handler(twg_orientation_cb_t cb);
void twg_mobile_register_clipboard_handlers(
    twg_set_clipboard_cb_t set_cb,
    twg_request_clipboard_cb_t request_paste_cb
);
void twg_mobile_deliver_clipboard_text(const char *text);
void twg_mobile_register_video_decoder(
    twg_video_probe_cb_t probe_cb,
    twg_video_open_cb_t open_cb,
    twg_video_read_frame_cb_t read_cb,
    twg_video_close_cb_t close_cb,
    twg_audio_extract_pcm_cb_t audio_pcm_cb
);
void twg_mobile_deliver_picked_file(const char *slot_id, const char *local_path);

#endif
