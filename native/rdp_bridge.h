#ifndef RDP_MANAGER_BRIDGE_H
#define RDP_MANAGER_BRIDGE_H
#include <stdint.h>
#include <stddef.h>
typedef struct RdpBridge RdpBridge;
/* Frame result: 0 error, 1 consumed, 2 busy (retain dirty framebuffer). */
typedef int (*RdpFrame)(void*, const uint8_t*, uint32_t, uint32_t, uint32_t);
enum { RDP_CERT_CHANGED = 1, RDP_CERT_GATEWAY = 2 };
typedef int (*RdpCertificate)(void*, int, const char*, uint16_t, const char*, const char*, const char*, const char*, const char*);
typedef void (*RdpClipboard)(void*, const char*);
typedef struct { const char* source; const char* remote_name; uint64_t size; int directory; uint64_t identity[6]; } RdpClipboardFile;
int rdp_manager_initialize(void);
const char* rdp_manager_build_config(void);
RdpBridge* rdp_manager_new(const char* host, uint16_t port, const char* user,
                          const char* password, const char* domain, const char* shared_folder, int smartcards, int printers, int audio_playback, int microphone, int legacy_rdp,
    const char* gateway_host, uint16_t gateway_port,
    const char* gateway_user, const char* gateway_domain, const char* gateway_password, uint32_t width, uint32_t height, uint32_t desktop_scale,
                          uint32_t keyboard_layout, uint32_t quality, int allow_hw, void* opaque, RdpFrame frame, RdpCertificate certificate, RdpClipboard clipboard);
int rdp_manager_clipboard_set_text(RdpBridge*, const char*);
typedef int (*RdpMountGuard)(void*, const char*);
void rdp_manager_clipboard_receive_files(RdpBridge*, RdpClipboard, RdpMountGuard);
int rdp_manager_clipboard_set_files(RdpBridge*, const RdpClipboardFile*, uint32_t);
int rdp_manager_unix_peer(RdpBridge*);
int rdp_manager_connect(RdpBridge*);
int rdp_manager_poll(RdpBridge*);
int rdp_manager_clipboard_complete(const RdpBridge*);
uint64_t rdp_manager_clipboard_bytes(const RdpBridge*);
int rdp_manager_clipboard_progress(RdpBridge*, uint64_t*, uint64_t*, int*, int*, uint32_t*, uint64_t*);
void rdp_manager_graphics_stats(RdpBridge*, char*, size_t);
int rdp_manager_input(RdpBridge*, uint32_t kind, uint16_t flags, uint16_t a, uint16_t b);
/* Thread-safe cancellation; wakes an active poll or aborts a pending connect. */
void rdp_manager_cancel(RdpBridge*);
/* Thread-safe input notification; lifetime protected by the Rust native mutex. */
void rdp_manager_wake(RdpBridge*);
/* Owner only: reset notification BEFORE draining the input queues. */
void rdp_manager_prepare_input(RdpBridge*);
uint32_t rdp_manager_error(RdpBridge*);
int rdp_manager_retryable(RdpBridge*, int connected);
const char* rdp_manager_error_name(RdpBridge*);
void rdp_manager_free(RdpBridge*);
#endif
