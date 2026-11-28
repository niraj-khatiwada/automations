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

/// Starts (or replaces) the engine. The config is
/// {"mappings":[{"id":str,"button":int,"key_code":int,"flags":int,"swallow":bool}]}.
const char *mb_engine_start(const char *config_json);

const char *mb_engine_stop(void);

/// Live engine state. See `BridgeStatus` in src/bridge.rs.
const char *mb_engine_status(void);

void mb_free(char *pointer);

#ifdef __cplusplus
}
#endif

#endif
