#ifndef MOUSE_BRIDGE_H
#define MOUSE_BRIDGE_H

// C ABI for the Swift mouse engine. Every function that returns `char *`
// returns a JSON string allocated with strdup; release it with `mb_free`.

#ifdef __cplusplus
extern "C" {
#endif

const char *mb_version(void);

/// {"accessibility":bool,"input_monitoring":bool,"post_events":bool}
const char *mb_permissions(void);

/// kind: 0 = accessibility, 1 = input monitoring, 2 = post events.
const char *mb_request_permission(int kind);

/// Opens the matching pane in System Settings.
/// kind: 0 = accessibility, 1 = input monitoring.
void mb_open_settings(int kind);

/// {"supported":bool,"bundled":bool,"enabled":bool,
///  "requires_approval":bool,"error":str?}
const char *mb_launch_at_login_status(void);

/// enabled: 0 = unregister, 1 = register. Returns the status snapshot above.
const char *mb_set_launch_at_login(int enabled);

/// Opens System Settings → General → Login Items.
void mb_open_login_items_settings(void);

/// Returns 1 when macOS launched the app as a login item, 0 otherwise.
int mb_launched_at_login(void);

/// {"installed":bool,"enabled":bool,"activity_only":bool,"visible":bool,
///  "running":bool,"state":str,"summary":str,"error":str?}
const char *mb_orca_menu_bar_status(void);

/// enabled/activity_only: 0 or 1. Returns the status snapshot above.
const char *mb_set_orca_menu_bar(int enabled, int activity_only);

void mb_open_orca(void);

/// Shows or hides the main Automations menu bar icon. 1 = visible, 0 = hidden.
void mb_set_menu_bar_icon(int visible);

/// Shows and focuses the main window from the menu bar or app reopen.
void mb_menu_bar_open(void);

/// Sets the app activation policy: 1 = regular (Dock icon), 0 = accessory (menu bar only).
void mb_menu_bar_set_activation_policy(int regular);
int mb_menu_bar_window_visible(void);

typedef void (*mb_menu_bar_toggle_denoiser_fn)(int enable);
typedef void (*mb_menu_bar_select_input_fn)(const char *uid);
void mb_menu_bar_set_audio_callbacks(
    mb_menu_bar_toggle_denoiser_fn toggle_denoiser,
    mb_menu_bar_select_input_fn select_input
);
const char *mb_menu_bar_audio_snapshot(void);

/// Starts (or replaces) the engine. The config is
/// {"mappings":[{"id":str,"button":int,"key_code":int,"flags":int,"swallow":bool}],
///  "scroll_speed":double}. A scroll speed other than 1.0 keeps the tap running
/// even when there are no mappings. Only non-continuous wheel events are scaled.
const char *mb_engine_start(const char *config_json);

const char *mb_engine_stop(void);

/// Live engine state. See `BridgeStatus` in src/bridge.rs.
const char *mb_engine_status(void);

/// {"available":bool,"value":double} for the external mouse.
const char *mb_pointer_speed(void);

/// Live-set the external mouse pointer speed (0.0–3.0). Trackpads are untouched.
const char *mb_set_pointer_speed(double speed);

void mb_free(char *pointer);

typedef void (*mb_clean_mic_push_fn)(const float *samples, unsigned int frame_count, double sample_rate);
typedef void (*mb_clean_mic_pull_fn)(float *samples, unsigned int frame_count, double sample_rate);
typedef void (*mb_clean_mic_shutdown_fn)(void);

void mb_clean_mic_set_callbacks(
    mb_clean_mic_push_fn push_input,
    mb_clean_mic_pull_fn pull_output,
    mb_clean_mic_shutdown_fn shutdown
);
const char *mb_clean_mic_status(void);
unsigned long long mb_clean_mic_revision(void);
const char *mb_clean_mic_set_config(int on_demand, const char *preferred_physical_uid);
const char *mb_clean_mic_start(void);
const char *mb_clean_mic_stop(void);
int mb_clean_mic_restore_default_input(const char *preferred_uid);
const char *mb_clean_mic_request_permission(void);
void mb_clean_mic_open_mic_settings(void);
const char *mb_clean_mic_install_driver(void);
int mb_clean_mic_push_audio(const float *samples, unsigned int frame_count, double *out_sample_rate);
void mb_clean_mic_log(int is_error, const char *message);

#ifdef __cplusplus
}
#endif

#endif
