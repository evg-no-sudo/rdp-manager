#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "clipboard_limits.h"
#include <search.h>
#include <strings.h>
#include "rdp_bridge.h"
#include <freerdp/freerdp.h>
#include <freerdp/error.h>
#include <freerdp/settings.h>
#include <freerdp/input.h>
#include <freerdp/update.h>
#include <freerdp/gdi/gdi.h>
#include <freerdp/gdi/gfx.h>
#include <freerdp/channels/audin.h>
#include <freerdp/client/rdpgfx.h>
#include <freerdp/client/disp.h>
#include <freerdp/client/cliprdr.h>
#include <freerdp/client/client_cliprdr_file.h>
#include <freerdp/client/channels.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/event.h>
#include <freerdp/codec/color.h>
#include <freerdp/crypto/certificate.h>
#include <freerdp/utils/helpers.h>
#include <winpr/synch.h>
#include <winpr/sysinfo.h>
#include <winpr/ssl.h>
#include <winpr/user.h>
#include <winpr/string.h>
#include <winpr/file.h>
#include <winpr/shell.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <fcntl.h>
#include <errno.h>
#include <sys/stat.h>
#include <unistd.h>

/* FreeRDP 3.32 uses a single FUSE mount path per process. */
static atomic_bool clipboard_mount_in_use;

#define CLIPBOARD_READ_SLOTS 8

typedef struct {
    HANDLE thread;
    char* path;
    UINT64 size, offset, generation;
    uint64_t identity[6];
    UINT32 length, stream_id, file_index;
    BYTE* data;
    BOOL success;
} ClipboardRead;

typedef struct ClipboardRange {
    UINT64 start, end;
    struct ClipboardRange* next;
} ClipboardRange;

struct RdpBridge {
    freerdp* instance;
    HANDLE input_event;
    atomic_uint_fast64_t input_wakes, input_scans, input_unicode;
    void* opaque;
    RdpFrame frame;
    RdpCertificate certificate;
    RdpClipboard clipboard_callback;
    CliprdrClientContext* clipboard;
    atomic_bool clipboard_ready;
    BOOL descriptors_sent;
    atomic_uint clipboard_flags;
    CliprdrFileContext* remote_files;
    BOOL clipboard_mount_reserved;
    wClipboard* remote_clipboard;
    RdpClipboard files_callback;
    RdpMountGuard guard_mount;
    UINT32 requested_format, offered_format;
    BOOL requested_files, offered_files, request_superseded;
    char* clipboard_text;
    RdpClipboardFile* clipboard_files;
    ClipboardRead clipboard_reads[CLIPBOARD_READ_SLOTS];
    UINT64 clipboard_generation;
    atomic_uint_fast64_t clipboard_bytes;
    atomic_bool clipboard_complete;
    ClipboardRange** clipboard_ranges;
    size_t clipboard_range_count;
    UINT64 clipboard_total, clipboard_covered;
    BOOL clipboard_started, clipboard_failed;
    UINT32 clipboard_file_count;
    CRITICAL_SECTION clipboard_lock;
    atomic_int cancelled;
    atomic_int connected;
    atomic_int frame_dirty;
    CRITICAL_SECTION graphics_lock;
    int surface_frame_open, order_frame_open;
    pSurfaceFrameMarker surface_marker;
    pFrameMarker order_marker;
    RdpgfxClientContext* gfx;
    DispClientContext* disp;
    BOOL disp_ready, layout_pending;
    UINT64 layout_retry_at;
    UINT64 disp_max_area;
    UINT32 desired_width, desired_height, sent_width, sent_height, desired_scale, sent_scale, resize_requests;
    pcRdpgfxStartFrame gfx_start;
    pcRdpgfxEndFrame gfx_end;
    UINT64 last_frame_ms;
    atomic_uint_fast64_t paints;
    UINT64 complete_frames, publications, copy_us;
    UINT32 classic_codec;
    pSurfaceBits surface_bits;
    pBitmapUpdate bitmap_update;
    UINT32 last_codec;
    UINT32 channel_loads;
    BOOL audio_playback;
    pcRdpgfxSurfaceCommand gfx_command;
    int gdi_ready;
    uint8_t held_keys[512];
    uint16_t held_mouse,held_extended,last_x,last_y,last_unicode;
    int unicode_down;
};
typedef struct { rdpContext context; RdpBridge* bridge; } BridgeContext;
static RdpBridge* bridge_of(rdpContext* ctx) { return ((BridgeContext*)ctx)->bridge; }
int rdp_manager_initialize(void) {
    return winpr_InitializeSSL(WINPR_SSL_INIT_DEFAULT | WINPR_SSL_INIT_ENABLE_LOCKING)
        && freerdp_setApplicationDetails("RdpManager", "RdpManager", 1)
        && freerdp_register_addin_provider(freerdp_channels_load_static_addin_entry, 0) == 0;
}
static int publish_frame(RdpBridge* bridge, BOOL boundary);
static UINT gfx_start_frame(RdpgfxClientContext* gfx, const RDPGFX_START_FRAME_PDU* frame) {
    rdpGdi* gdi = gfx->custom;
    RdpBridge* bridge = bridge_of(gdi->context);
    EnterCriticalSection(&bridge->graphics_lock);
    UINT result = bridge->gfx_start(gfx, frame);
    LeaveCriticalSection(&bridge->graphics_lock);
    return result;
}
static UINT gfx_end_frame(RdpgfxClientContext* gfx, const RDPGFX_END_FRAME_PDU* frame) {
    rdpGdi* gdi = gfx->custom;
    RdpBridge* bridge = bridge_of(gdi->context);
    EnterCriticalSection(&bridge->graphics_lock);
    UINT result = bridge->gfx_end(gfx, frame);
    if (result == CHANNEL_RC_OK) {
        bridge->complete_frames++;
        if (!publish_frame(bridge, TRUE)) result = ERROR_INTERNAL_ERROR;
    }
    LeaveCriticalSection(&bridge->graphics_lock);
    return result;
}
static UINT gfx_surface_command(RdpgfxClientContext* gfx, const RDPGFX_SURFACE_COMMAND* command) {
    rdpGdi* gdi = gfx->custom;
    RdpBridge* bridge = bridge_of(gdi->context);
    EnterCriticalSection(&bridge->graphics_lock);
    bridge->last_codec = command->codecId;
    UINT result = bridge->gfx_command(gfx, command);
    LeaveCriticalSection(&bridge->graphics_lock);
    return result;
}
static UINT display_caps(DispClientContext* disp, UINT32 monitors, UINT32 a, UINT32 b) {
    RdpBridge* bridge = disp->custom;
    EnterCriticalSection(&bridge->graphics_lock);
    /* Bound the product before multiplying by the monitor count. */
    const UINT64 per_monitor = (UINT64)a * b;
    bridge->disp_max_area = (per_monitor > 16777216 ? 16777216 : per_monitor) * monitors;
    bridge->disp_ready = bridge->disp_max_area >= 200u * 200u;
    bridge->layout_pending = TRUE;
    LeaveCriticalSection(&bridge->graphics_lock);
    return CHANNEL_RC_OK;
}
static UINT32 physical_mm(UINT32 pixels, UINT32 percent) {
    return (pixels * 2540u + 48u * percent) / (96u * percent);
}
static UINT32 device_scale(UINT32 percent) {
    return percent >= 180 ? 180 : percent >= 140 ? 140 : 100;
}
/* Use one factor for both axes, subject to the 200-pixel protocol minimum. */
static UINT32 scaled_dimension(UINT32 pixels, UINT32 factor) {
    UINT32 scaled = ((pixels * factor) / 8192u) & ~1u;
    return scaled < 200 ? 200 : scaled;
}
static void fit_display_area(UINT32* width, UINT32* height, UINT64 limit) {
    if ((UINT64)*width * *height <= limit) return;
    UINT32 low = 0, high = 8192;
    while (low < high) {
        UINT32 mid = (low + high + 1) / 2;
        UINT32 w = scaled_dimension(*width, mid);
        UINT32 h = scaled_dimension(*height, mid);
        if ((UINT64)w * h <= limit) low = mid;
        else high = mid - 1;
    }
    *width = scaled_dimension(*width, low);
    *height = scaled_dimension(*height, low);
}
static void send_desktop_size(RdpBridge* bridge) {
    EnterCriticalSection(&bridge->graphics_lock);
    UINT32 w = bridge->desired_width, h = bridge->desired_height;
    // Some xrdp versions accept a layout before their desktop is ready.
    // Retry once, only if the framebuffer still has the wrong dimensions.
    BOOL retry = FALSE;
    if (bridge->layout_retry_at && GetTickCount64() >= bridge->layout_retry_at) {
        bridge->layout_retry_at = 0;
        rdpGdi *gdi = bridge->instance->context->gdi;
        retry = gdi && ((UINT32)gdi->width != bridge->sent_width ||
                        (UINT32)gdi->height != bridge->sent_height);
    }
    if (bridge->disp && bridge->disp_ready && (bridge->layout_pending || retry) && w && h) {
        bridge->layout_pending = FALSE;
        fit_display_area(&w, &h, bridge->disp_max_area);
        if (retry || w != bridge->sent_width || h != bridge->sent_height || bridge->desired_scale != bridge->sent_scale) {
            DISPLAY_CONTROL_MONITOR_LAYOUT monitor = {0};
            monitor.Flags = DISPLAY_CONTROL_MONITOR_PRIMARY;
            monitor.Width = w; monitor.Height = h;
            monitor.PhysicalWidth = physical_mm(w, bridge->desired_scale);
            monitor.PhysicalHeight = physical_mm(h, bridge->desired_scale);
            monitor.DesktopScaleFactor = bridge->desired_scale;
            monitor.DeviceScaleFactor = device_scale(bridge->desired_scale);
            if (bridge->disp->SendMonitorLayout(bridge->disp, 1, &monitor) == CHANNEL_RC_OK) {
                bridge->layout_retry_at = retry ? 0 : GetTickCount64() + 1800;
                bridge->resize_requests++;
                bridge->sent_width = w;
                bridge->sent_height = h;
                bridge->sent_scale = bridge->desired_scale;
            } else bridge->disp_ready = FALSE;
        }
    }
    LeaveCriticalSection(&bridge->graphics_lock);
}
static void clipboard_trace(const char* message) {
    if (getenv("RDP_MANAGER_TRACE_CLIPBOARD"))
        fprintf(stderr, "[rdp-clipboard] %s\n", message);
}
void rdp_manager_clipboard_receive_files(RdpBridge* bridge, RdpClipboard callback, RdpMountGuard guard) {
    bridge->guard_mount = guard;
    bridge->files_callback = callback;
}
static void clipboard_clear_files(RdpBridge* bridge);
static void clipboard_error(RdpBridge* bridge, const char* code) {
    if (bridge->files_callback) bridge->files_callback(bridge->opaque, code);
}
static UINT clipboard_capabilities(CliprdrClientContext* context, const CLIPRDR_CAPABILITIES* caps) {
    RdpBridge* bridge = context->rdpcontext ? bridge_of(context->rdpcontext) : context->custom;
    if (!caps->cCapabilitiesSets || !caps->capabilitySets)
        return CHANNEL_RC_OK;
    const CLIPRDR_CAPABILITY_SET* set = caps->capabilitySets;
    if (set->capabilitySetType == CB_CAPSTYPE_GENERAL &&
        set->capabilitySetLength >= CB_CAPSTYPE_GENERAL_LEN) {
        const CLIPRDR_GENERAL_CAPABILITY_SET* general = (const void*)set;
        bridge->clipboard_flags = general->generalFlags & CB_HUGE_FILE_SUPPORT_ENABLED;
        if (bridge->remote_files && !cliprdr_file_context_remote_set_flags(bridge->remote_files, general->generalFlags))
            return ERROR_INTERNAL_ERROR;
    }
    return CHANNEL_RC_OK;
}
static RdpBridge* clipboard_bridge(CliprdrClientContext* context) {
    return context->rdpcontext ? bridge_of(context->rdpcontext) : context->custom;
}
static UINT clipboard_request_offer(CliprdrClientContext* context) {
    RdpBridge* bridge = clipboard_bridge(context);
    if (bridge->requested_format || !bridge->offered_format) return CHANNEL_RC_OK;
    bridge->requested_format = bridge->offered_format;
    bridge->requested_files = bridge->offered_files;
    bridge->request_superseded = FALSE;
    bridge->offered_format = 0;
    CLIPRDR_FORMAT_DATA_REQUEST request = { .common.msgType = CB_FORMAT_DATA_REQUEST,
        .requestedFormatId = bridge->requested_format };
    return context->ClientFormatDataRequest(context, &request);
}
static UINT clipboard_advertise(RdpBridge* bridge) {
    if (!bridge->clipboard || !bridge->clipboard_ready) return CHANNEL_RC_OK;
    EnterCriticalSection(&bridge->clipboard_lock);
    if (!bridge->clipboard_flags) {
        for (UINT32 i = 0; i < bridge->clipboard_file_count; i++) {
            if (bridge->clipboard_files[i].size >= (1ULL << 31)) {
                clipboard_clear_files(bridge);
                clipboard_error(bridge, "!huge");
                break;
            }
        }
    }
    CLIPRDR_FORMAT format = bridge->clipboard_files
        ? (CLIPRDR_FORMAT){ .formatId = 0xC001, .formatName = "FileGroupDescriptorW" }
        : (CLIPRDR_FORMAT){ .formatId = CF_UNICODETEXT };
    CLIPRDR_FORMAT_LIST list = { .common = { .msgType = CB_FORMAT_LIST },
                                 .numFormats = bridge->clipboard_text || bridge->clipboard_files ? 1 : 0,
                                 .formats = bridge->clipboard_text || bridge->clipboard_files ? &format : NULL };
    LeaveCriticalSection(&bridge->clipboard_lock);
    return bridge->clipboard->ClientFormatList(bridge->clipboard, &list);
}
static UINT clipboard_ready(CliprdrClientContext* context, const CLIPRDR_MONITOR_READY* ready) {
    (void)ready;
    RdpBridge* bridge = clipboard_bridge(context);
    CLIPRDR_GENERAL_CAPABILITY_SET general = {
        .capabilitySetType = CB_CAPSTYPE_GENERAL,
        .capabilitySetLength = CB_CAPSTYPE_GENERAL_LEN,
        .version = CB_CAPS_VERSION_2,
        .generalFlags = CB_USE_LONG_FORMAT_NAMES | CB_STREAM_FILECLIP_ENABLED |
                        CB_FILECLIP_NO_FILE_PATHS | CB_HUGE_FILE_SUPPORT_ENABLED
    };
    CLIPRDR_CAPABILITIES caps = { .common = { .msgType = CB_CLIP_CAPS },
        .cCapabilitiesSets = 1, .capabilitySets = (CLIPRDR_CAPABILITY_SET*)&general };
    UINT result = context->ClientCapabilities(context, &caps);
    if (result == CHANNEL_RC_OK) bridge->clipboard_ready = TRUE;
    return result == CHANNEL_RC_OK ? clipboard_advertise(bridge) : result;
}
static UINT clipboard_server_list(CliprdrClientContext* context, const CLIPRDR_FORMAT_LIST* list) {
    CLIPRDR_FORMAT_LIST_RESPONSE response = { .common = {
        .msgType = CB_FORMAT_LIST_RESPONSE, .msgFlags = CB_RESPONSE_OK } };
    UINT result = context->ClientFormatListResponse(context, &response);
    if (result != CHANNEL_RC_OK) return result;
    RdpBridge* bridge = clipboard_bridge(context);
    bridge->offered_format = 0;
    bridge->offered_files = FALSE;
    bridge->request_superseded = bridge->requested_format != 0;
    if (bridge->remote_files) {
        bridge->files_callback(bridge->opaque, "");
        result = cliprdr_file_context_notify_new_server_format_list(bridge->remote_files);
        if (result != CHANNEL_RC_OK) return result;
    }
    for (UINT32 i = 0; i < list->numFormats; i++) {
        const CLIPRDR_FORMAT* format = &list->formats[i];
        if (format->formatId && format->formatName &&
            strcmp(format->formatName, "FileGroupDescriptorW") == 0) {
            if (!bridge->remote_files) {
                clipboard_error(bridge, "!fuse");
                continue;
            }
            clipboard_trace("requesting remote file list");
            bridge->offered_format = format->formatId;
            bridge->offered_files = TRUE;
            break;
        }
        if (format->formatId == CF_UNICODETEXT) bridge->offered_format = CF_UNICODETEXT;
    }
    return clipboard_request_offer(context);
}
static BOOL clipboard_component(const char* name) {
    size_t len = strlen(name);
    if (!len || len > 255 || name[len-1] == '.' || name[len-1] == ' ' || strpbrk(name, "\\/:\"<>|?*")) return FALSE;
    for (const unsigned char* p = (const unsigned char*)name; *p; ++p)
        if (*p < 32) return FALSE;
    size_t stem = strcspn(name, ".");
    while (stem && name[stem-1] == ' ') --stem;
    if (stem == 3 && (!strncasecmp(name,"CON",3) || !strncasecmp(name,"PRN",3) ||
                      !strncasecmp(name,"AUX",3) || !strncasecmp(name,"NUL",3))) return FALSE;
    if (!strncasecmp(name,"COM",3) || !strncasecmp(name,"LPT",3)) {
        if (stem == 4 && name[3] >= '1' && name[3] <= '9') return FALSE;
        if (stem == 5 && (unsigned char)name[3] == 0xc2 &&
            ((unsigned char)name[4] == 0xb9 || (unsigned char)name[4] == 0xb2 ||
             (unsigned char)name[4] == 0xb3)) return FALSE;
    }
    return TRUE;
}

/* Validate before giving FreeRDP a selection. Every parent must already exist.
 * hsearch_r borrows the keys until hdestroy_r. */
static const char* clipboard_validate(const BYTE* data, UINT32 size, UINT32 flags,
                                      FILEDESCRIPTORW** result, UINT32* result_count) {
    if (!data || size < 4) return "!invalid";
    UINT32 n = data[0] | ((UINT32)data[1] << 8) | ((UINT32)data[2] << 16) | ((UINT32)data[3] << 24);
    if (n > RDPM_MAX_ENTRIES) return "!limit";
    if (!n || size != 4 + n * 592u) return "!invalid";
    FILEDESCRIPTORW* files = NULL;
    UINT32 count = 0;
    struct hsearch_data index = {0};
    char** names = calloc(n, sizeof(*names));
    const char* error = "!invalid";
    if (!names || !hcreate_r(n * 2, &index) ||
        cliprdr_parse_file_list(data, size, &files, &count) != CHANNEL_RC_OK || count != n) goto done;
    for (UINT32 i = 0; i < count; ++i) {
        FILEDESCRIPTORW* file = &files[i];
        if (file->cFileName[259] || file->dwFileAttributes & (FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT)) goto done;
        if (file->dwFlags & FD_FILESIZE) {
            if (file->nFileSizeHigh > INT32_MAX) goto done;
            if (!(flags & CB_HUGE_FILE_SUPPORT_ENABLED) &&
                (file->nFileSizeHigh || file->nFileSizeLow > INT32_MAX)) {
                error = "!huge";
                goto done;
            }
        }
        char* path = names[i] = ConvertWCharToUtf8Alloc(file->cFileName, NULL);
        if (!path) goto done;
        char* slash = strrchr(path, '\\');
        if (!clipboard_component(slash ? slash + 1 : path)) goto done;
        ENTRY key = {path, file}, *found = NULL;
        if (slash) {
            *slash = 0;
            if (!hsearch_r(key, FIND, &found, &index) ||
                !(((FILEDESCRIPTORW*)found->data)->dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)) goto done;
            *slash = '\\';
        }
        if (!hsearch_r(key, ENTER, &found, &index) || found->data != file) goto done;
    }
    error = NULL;
done:
    if (index.table) hdestroy_r(&index);
    if (names) for (UINT32 i = 0; i < n; ++i) free(names[i]);
    free(names);
    if (!error && result && result_count) {
        *result = files;
        *result_count = count;
    } else free(files);
    return error;
}
static UINT clipboard_server_data(CliprdrClientContext* context, const CLIPRDR_FORMAT_DATA_RESPONSE* response) {
    RdpBridge* bridge = clipboard_bridge(context);
    UINT32 format = bridge->requested_format;
    bridge->requested_format = 0;
    if (format && !bridge->request_superseded && bridge->requested_files &&
        (!(response->common.msgFlags & CB_RESPONSE_OK) || !response->requestedFormatData))
        clipboard_error(bridge, "!invalid");
    if (!format || bridge->request_superseded || !(response->common.msgFlags & CB_RESPONSE_OK) ||
        !response->requestedFormatData)
        return clipboard_request_offer(context);
    UINT32 size = response->common.dataLen;
    if (bridge->requested_files)
        clipboard_trace("received remote file list response");
    if (bridge->requested_files) {
        if (getenv("RDP_MANAGER_TRACE_CLIPBOARD")) fprintf(stderr, "[rdp-clipboard] size=%u flags=%u\n", size, bridge->clipboard_flags);
        FILEDESCRIPTORW* files = NULL;
        UINT32 count = 0;
        const char* error = clipboard_validate(response->requestedFormatData, size,
                                               bridge->clipboard_flags, &files, &count);
        if (error) {
            clipboard_error(bridge, error);
            return CHANNEL_RC_OK;
        }
        BOOL published = FALSE;
        wClipboard* clipboard = bridge->remote_clipboard;
        if (cliprdr_file_context_update_server_data(bridge->remote_files, clipboard,
                response->requestedFormatData, size)) {
            const char* base = ClipboardGetDelegate(clipboard)->basePath;
            if (base && !strchr(base, '\n')) {
                char* paths = NULL;
                size_t length = 0;
                FILE* output = open_memstream(&paths, &length);
                if (output) {
                    BOOL valid = TRUE;
                    for (UINT32 i = 0; i < count; i++) {
                        const WCHAR* wide = files[i].cFileName;
                        size_t j = 0;
                        while (wide[j] && wide[j] != '\\') j++;
                        if (wide[j]) continue;
                        char* name = ConvertWCharToUtf8Alloc(wide, NULL);
                        if (!name || fprintf(output, "%s/%s\n", base, name) < 0) valid = FALSE;
                        free(name);
                    }
                    if (fclose(output) == 0 && valid && length && length <= RDPM_MAX_PATH_BYTES) {
                        bridge->files_callback(bridge->opaque, paths);
                        published = TRUE;
                    }
                    else clipboard_trace("could not generate local file paths");
                    free(paths);
                }
            }
        } else clipboard_trace("could not expose remote files through FUSE");
        free(files);
        if (!published) clipboard_error(bridge, "!invalid");
    } else if (size >= 2 && size <= 2 * 1024 * 1024 && size % 2 == 0) {
        WCHAR* wide = calloc(size / 2 + 1, sizeof(WCHAR));
        if (!wide) return CHANNEL_RC_NO_MEMORY;
        memcpy(wide, response->requestedFormatData, size);
        char* utf8 = ConvertWCharToUtf8Alloc(wide, NULL);
        free(wide);
        if (utf8) { bridge->clipboard_callback(bridge->opaque, utf8); free(utf8); }
    }

    return CHANNEL_RC_OK;
}
static UINT clipboard_server_request(CliprdrClientContext* context, const CLIPRDR_FORMAT_DATA_REQUEST* request) {
    RdpBridge* bridge = clipboard_bridge(context);
    CLIPRDR_FORMAT_DATA_RESPONSE response = { .common = { .msgType = CB_FORMAT_DATA_RESPONSE } };
    WCHAR* wide = NULL;
    BYTE* file_data = NULL;
    UINT32 file_length = 0;
    size_t chars = 0;
    EnterCriticalSection(&bridge->clipboard_lock);
    if (request->requestedFormatId == CF_UNICODETEXT && bridge->clipboard_text)
        wide = ConvertUtf8ToWCharAlloc(bridge->clipboard_text, &chars);
    else if (request->requestedFormatId == 0xC001 && bridge->clipboard_files) {
        FILEDESCRIPTORW* descriptors = calloc(bridge->clipboard_file_count, sizeof(*descriptors));
        if (descriptors) {
            BOOL valid = TRUE;
            for (UINT32 i = 0; i < bridge->clipboard_file_count; i++) {
                FILEDESCRIPTORW* d = &descriptors[i];
                d->dwFlags = FD_ATTRIBUTES | FD_FILESIZE | FD_UNICODE;
                d->dwFileAttributes = bridge->clipboard_files[i].directory ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
                d->nFileSizeHigh = (UINT32)(bridge->clipboard_files[i].size >> 32);
                d->nFileSizeLow = (UINT32)bridge->clipboard_files[i].size;
                size_t count = 0;
                WCHAR* name = ConvertUtf8ToWCharAlloc(bridge->clipboard_files[i].remote_name, &count);
                if (!name || count > 259) valid = FALSE;
                else memcpy(d->cFileName, name, (count + 1) * sizeof(WCHAR));
                free(name);
                if (!valid) break;
            }
            if (valid && cliprdr_serialize_file_list_ex(CB_STREAM_FILECLIP_ENABLED | bridge->clipboard_flags, descriptors, bridge->clipboard_file_count,
                                                     &file_data, &file_length) != CHANNEL_RC_OK) file_data = NULL;
            bridge->descriptors_sent = file_data != NULL;
            free(descriptors);
        }
    }
    LeaveCriticalSection(&bridge->clipboard_lock);
    if (!file_data && request->requestedFormatId == 0xC001) clipboard_error(bridge, "!invalid");
    if (file_data) {
        response.common.msgFlags = CB_RESPONSE_OK;
        response.common.dataLen = file_length;
        response.requestedFormatData = file_data;
    } else if (wide && chars < 1024 * 1024) {
        response.common.msgFlags = CB_RESPONSE_OK;
        response.common.dataLen = (UINT32)((chars + 1) * sizeof(WCHAR));
        response.requestedFormatData = (const BYTE*)wide;
    } else response.common.msgFlags = CB_RESPONSE_FAIL;
    UINT result = context->ClientFormatDataResponse(context, &response);
    free(wide);
    free(file_data);
    return result;
}
/* Walk from / without following a symlink, including in parent directories.
 * The path belongs to this job and is no longer needed after open. */
static int clipboard_open(char* path) {
    if (*path != '/') return -1;
    int fd = open("/", O_PATH | O_DIRECTORY | O_CLOEXEC);
    char* rest = path + 1;
    while (fd >= 0 && rest) {
        char* part = strsep(&rest, "/");
        int next = -1;
        if (*part && strcmp(part, ".") && strcmp(part, ".."))
            next = openat(fd, part, O_NOFOLLOW | O_CLOEXEC |
                          (rest ? O_PATH | O_DIRECTORY : O_RDONLY | O_NONBLOCK));
        close(fd);
        fd = next;
    }
    return fd;
}
static BOOL clipboard_matches(int fd, const ClipboardRead* read) {
    struct stat st;
    if (fstat(fd, &st) || !S_ISREG(st.st_mode) || (UINT64)st.st_size != read->size) return FALSE;
    const uint64_t identity[] = {st.st_dev, st.st_ino, st.st_mtim.tv_sec, st.st_mtim.tv_nsec,
                                 st.st_ctim.tv_sec, st.st_ctim.tv_nsec};
    return !memcmp(identity, read->identity, sizeof(identity));
}
static DWORD WINAPI clipboard_read_block(void* opaque) {
    ClipboardRead* read = opaque;
    int fd = clipboard_open(read->path);
    if (fd < 0) return 0;
    if (clipboard_matches(fd, read)) {
        read->data = malloc(read->length ? read->length : 1);
        if (read->data) {
            size_t done = 0;
            while (done < read->length) {
                ssize_t length = pread(fd, read->data + done, read->length - done,
                                       (off_t)(read->offset + done));
                if (length < 0 && errno == EINTR) continue;
                if (length <= 0) break;
                done += (size_t)length;
            }
            read->success = done == read->length && clipboard_matches(fd, read);
        }
    }
    close(fd);
    return 0;
}
static void clipboard_release_read(ClipboardRead* read) {
    CloseHandle(read->thread);
    free(read->path);
    free(read->data);
    *read = (ClipboardRead){0};
}
static BOOL clipboard_start_read(RdpBridge* bridge, const RdpClipboardFile* file,
                                 UINT32 stream_id, UINT32 file_index, UINT64 offset, UINT32 length) {
    for (size_t i = 0; i < CLIPBOARD_READ_SLOTS; i++) {
        ClipboardRead* read = &bridge->clipboard_reads[i];
        if (read->thread) continue;
        *read = (ClipboardRead){ .path = strdup(file->source), .size = file->size,
            .offset = offset, .length = length, .stream_id = stream_id,
            .generation = bridge->clipboard_generation, .file_index = file_index };
        if (!read->path) return FALSE;
        memcpy(read->identity, file->identity, sizeof(read->identity));
        read->thread = CreateThread(NULL, 0, clipboard_read_block, read, 0, NULL);
        if (read->thread) { SetEvent(bridge->input_event); return TRUE; }
        free(read->path);
        *read = (ClipboardRead){0};
        return FALSE;
    }
    return FALSE;
}
/* Track the union of acknowledged ranges so repeated or out-of-order reads
   cannot make the clipboard offer appear complete prematurely. */
static void clipboard_record_range(RdpBridge* bridge, const ClipboardRead* read) {
    if (!read->length || !bridge->clipboard_ranges) return;
    ClipboardRange** next = &bridge->clipboard_ranges[read->file_index];
    UINT64 start = read->offset, end = start + read->length;
    while (*next && (*next)->end < start) next = &(*next)->next;

    ClipboardRange* range = *next;
    if (!range || range->start > end) {
        if (bridge->clipboard_range_count >= RDPM_MAX_RANGES) { bridge->clipboard_failed = TRUE; return; }
        range = malloc(sizeof(*range));
        if (!range) { bridge->clipboard_failed = TRUE; return; }
        *range = (ClipboardRange){ start, end, *next };
        *next = range;
        bridge->clipboard_range_count++;
    } else {
        bridge->clipboard_covered -= range->end - range->start;
        if (start < range->start) range->start = start;
        if (end > range->end) range->end = end;
        while (range->next && range->next->start <= range->end) {
            ClipboardRange* merged = range->next;
            bridge->clipboard_covered -= merged->end - merged->start;
            if (merged->end > range->end) range->end = merged->end;
            range->next = merged->next;
            free(merged);
            bridge->clipboard_range_count--;
        }
    }
    bridge->clipboard_covered += range->end - range->start;
    atomic_store(&bridge->clipboard_bytes, bridge->clipboard_covered);
    atomic_store(&bridge->clipboard_complete,
                 bridge->clipboard_total > 0 && bridge->clipboard_covered == bridge->clipboard_total);
}

static BOOL clipboard_flush_reads(RdpBridge* bridge) {
    BOOL ok = TRUE;
    for (size_t i = 0; i < CLIPBOARD_READ_SLOTS; i++) {
        EnterCriticalSection(&bridge->clipboard_lock);
        ClipboardRead* slot = &bridge->clipboard_reads[i];
        if (!slot->thread || WaitForSingleObject(slot->thread, 0) != WAIT_OBJECT_0) {
            LeaveCriticalSection(&bridge->clipboard_lock);
            continue;
        }
        ClipboardRead read = *slot;
        if (read.generation != bridge->clipboard_generation) read.success = FALSE;
        *slot = (ClipboardRead){0};
        LeaveCriticalSection(&bridge->clipboard_lock);
        if (bridge->clipboard) {
            CLIPRDR_FILE_CONTENTS_RESPONSE response = {
                .common = { .msgType = CB_FILECONTENTS_RESPONSE,
                    .msgFlags = read.success ? CB_RESPONSE_OK : CB_RESPONSE_FAIL },
                .streamId = read.stream_id,
                .cbRequested = read.success ? read.length : 0,
                .requestedData = read.success ? read.data : NULL,
            };
            const BOOL sent = bridge->clipboard->ClientFileContentsResponse(bridge->clipboard,
                                                                          &response) == CHANNEL_RC_OK;
            if (!sent) ok = FALSE;
            EnterCriticalSection(&bridge->clipboard_lock);
            if (read.generation == bridge->clipboard_generation) {
                if (sent && read.success)
                    clipboard_record_range(bridge, &read);
                else
                    bridge->clipboard_failed = TRUE;
            }
            LeaveCriticalSection(&bridge->clipboard_lock);
        }
        clipboard_release_read(&read);
    }
    return ok;
}
static UINT clipboard_file_request(CliprdrClientContext* context, const CLIPRDR_FILE_CONTENTS_REQUEST* request) {
    RdpBridge* bridge = clipboard_bridge(context);
    CLIPRDR_FILE_CONTENTS_RESPONSE response = { .common = { .msgType = CB_FILECONTENTS_RESPONSE,
        .msgFlags = CB_RESPONSE_FAIL }, .streamId = request->streamId };
    BYTE size[8];
    BOOL queued = FALSE;
    EnterCriticalSection(&bridge->clipboard_lock);
    if (bridge->descriptors_sent && bridge->clipboard_files && request->listIndex < bridge->clipboard_file_count) {
        const RdpClipboardFile* file = &bridge->clipboard_files[request->listIndex];
        if (request->dwFlags == FILECONTENTS_SIZE) {
            for (size_t i = 0; i < sizeof(size); i++) size[i] = (BYTE)(file->size >> (8 * i));
            response.common.msgFlags = CB_RESPONSE_OK;
            response.cbRequested = sizeof(size);
            response.requestedData = size;
        } else if (request->dwFlags == FILECONTENTS_RANGE && !file->directory &&
                   request->cbRequested <= 1024 * 1024) {
            UINT64 offset = ((UINT64)request->nPositionHigh << 32) | request->nPositionLow;
            if (offset <= file->size && offset <= INT64_MAX) {
                UINT32 length = request->cbRequested;
                if (length > file->size - offset) length = (UINT32)(file->size - offset);
                bridge->clipboard_started = TRUE;
                queued = clipboard_start_read(bridge, file, request->streamId, request->listIndex, offset, length);
                if (!queued) bridge->clipboard_failed = TRUE;
            }
        }
    }
    if (!queued && request->dwFlags == FILECONTENTS_RANGE && bridge->clipboard_files) {
        bridge->clipboard_started = TRUE;
        bridge->clipboard_failed = TRUE;
    }
    LeaveCriticalSection(&bridge->clipboard_lock);
    return queued ? CHANNEL_RC_OK : context->ClientFileContentsResponse(context, &response);
}
static void clipboard_clear_files(RdpBridge* bridge) {
    for (UINT32 i = 0; i < bridge->clipboard_file_count; i++) {
        free((char*)bridge->clipboard_files[i].source);
        free((char*)bridge->clipboard_files[i].remote_name);
    }
    if (bridge->clipboard_ranges) {
        for (UINT32 i = 0; i < bridge->clipboard_file_count; i++) {
            ClipboardRange* range = bridge->clipboard_ranges[i];
            while (range) {
                ClipboardRange* next = range->next;
                free(range);
                range = next;
            }
        }
        free(bridge->clipboard_ranges);
        bridge->clipboard_ranges = NULL;
    }
    bridge->clipboard_total = bridge->clipboard_covered = 0;
    bridge->clipboard_started = bridge->clipboard_failed = FALSE;
    bridge->clipboard_range_count = 0;
    atomic_store(&bridge->clipboard_complete, FALSE);
    free(bridge->clipboard_files);
    bridge->clipboard_files = NULL;
    bridge->clipboard_file_count = 0;
    bridge->descriptors_sent = FALSE;
    bridge->clipboard_generation++;
    atomic_store(&bridge->clipboard_bytes, 0);
}
int rdp_manager_clipboard_set_text(RdpBridge* bridge, const char* text) {
    if (!bridge || !text || strlen(text) > 1024 * 1024) return 0;
    char* copy = *text ? strdup(text) : NULL;
    if (*text && !copy) return 0;
    EnterCriticalSection(&bridge->clipboard_lock);
    clipboard_clear_files(bridge);
    if (bridge->clipboard_text) { SecureZeroMemory(bridge->clipboard_text, strlen(bridge->clipboard_text)); free(bridge->clipboard_text); }
    bridge->clipboard_text = copy;
    LeaveCriticalSection(&bridge->clipboard_lock);
    return clipboard_advertise(bridge) == CHANNEL_RC_OK;
}
int rdp_manager_clipboard_set_files(RdpBridge* bridge, const RdpClipboardFile* files, UINT32 count) {
    if (!bridge || !files || !count) return 0;
    if (count > RDPM_MAX_ENTRIES) {
        clipboard_error(bridge, "!limit");
        return rdp_manager_clipboard_set_text(bridge, "");
    }
    size_t remaining = RDPM_MAX_PATH_BYTES;
    UINT64 total = 0;
    for (UINT32 i = 0; i < count; ++i) {
        size_t length = files[i].source ? strlen(files[i].source) + 1 : 0;
        if (!length || length > remaining || !files[i].remote_name ||
            strlen(files[i].remote_name) > 259 * 4 || files[i].size > INT64_MAX ||
            files[i].size > UINT64_MAX - total) goto fail;
        remaining -= length;
        if (!files[i].directory) total += files[i].size;
    }
    RdpClipboardFile* copy = calloc(count, sizeof(*copy));
    if (!copy) goto fail;
    for (UINT32 i = 0; i < count; i++) {
        copy[i] = files[i];
        copy[i].source = files[i].source ? strdup(files[i].source) : NULL;
        copy[i].remote_name = files[i].remote_name ? strdup(files[i].remote_name) : NULL;
        if (!copy[i].source || !copy[i].remote_name) {
            for (UINT32 j = 0; j <= i; j++) { free((char*)copy[j].source); free((char*)copy[j].remote_name); }
            free(copy); goto fail;
        }
    }
    EnterCriticalSection(&bridge->clipboard_lock);
    clipboard_clear_files(bridge);
    if (bridge->clipboard_text) { SecureZeroMemory(bridge->clipboard_text, strlen(bridge->clipboard_text));
        free(bridge->clipboard_text); bridge->clipboard_text = NULL; }
    bridge->clipboard_files = copy;
    bridge->clipboard_file_count = count;
    bridge->clipboard_ranges = calloc(count, sizeof(*bridge->clipboard_ranges));
    if (!bridge->clipboard_ranges) {
        LeaveCriticalSection(&bridge->clipboard_lock);
        goto fail;
    }
    bridge->clipboard_total = total;
    LeaveCriticalSection(&bridge->clipboard_lock);
    return clipboard_advertise(bridge) == CHANNEL_RC_OK;
fail:
    clipboard_error(bridge, "!invalid");
    return rdp_manager_clipboard_set_text(bridge, "");
}
static void channel_connected(void* context, const ChannelConnectedEventArgs* event) {
    rdpContext* ctx = context;
    if (strcmp(event->name, AUDIN_DVC_CHANNEL_NAME) == 0 &&
        getenv("RDP_MANAGER_TRACE_MICROPHONE"))
        fprintf(stderr, "[rdp-mic] Server opened AUDIO_INPUT\n");
    if (strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
        RdpBridge* bridge = bridge_of(ctx);
        CliprdrClientContext* clip = event->pInterface;
        bridge->clipboard = clip;
        bridge->clipboard_ready = FALSE;
        clip->custom = bridge;
        const BOOL separate_mounts =
            strstr(freerdp_get_build_config(), "WITH_RDP_MANAGER_CLIPBOARD_MOUNTS=ON") != NULL;
        if (bridge->files_callback && access("/dev/fuse", R_OK | W_OK) == 0 &&
            (separate_mounts || !atomic_exchange(&clipboard_mount_in_use, TRUE))) {
            bridge->clipboard_mount_reserved = !separate_mounts;
            CliprdrFileContext* files = cliprdr_file_context_new(bridge);
            if (files && cliprdr_file_context_has_local_support(files))
                bridge->remote_clipboard = ClipboardCreate();
            if (bridge->remote_clipboard && cliprdr_file_context_init(files, clip)) {
                bridge->remote_files = files;
#ifdef RDPM_CLIPRDR_MOUNT_PATH
                /* Guard the mount even before the first remote file offer. */
                if (!bridge->guard_mount(bridge->opaque, cliprdr_file_context_mount_path(files))) {
                    BOOL detached = cliprdr_file_context_uninit(files, clip);
                    (void)detached;
                    cliprdr_file_context_free(files);
                    bridge->remote_files = NULL;
                    clip->custom = bridge;
                    clip->ServerFileContentsResponse = NULL;
                }
#endif
            } else if (files) {
                cliprdr_file_context_free(files);
                clip->custom = bridge;
                clip->ServerFileContentsResponse = NULL;
            }
            if (!bridge->remote_files && bridge->clipboard_mount_reserved) {
                atomic_store(&clipboard_mount_in_use, FALSE);
                bridge->clipboard_mount_reserved = FALSE;
            }
            /* Local offers use the bridge's own reader and do not negotiate locking. */
            clip->ServerLockClipboardData = NULL;
            clip->ServerUnlockClipboardData = NULL;
        }
        if (bridge->files_callback)
            clipboard_trace(bridge->remote_files ? "FUSE receiver initialized" :
                "FUSE receiver unavailable (check /dev/fuse, FreeRDP build and concurrent sessions)");
        clip->ServerCapabilities = clipboard_capabilities;
        clip->MonitorReady = clipboard_ready;
        clip->ServerFormatList = clipboard_server_list;
        clip->ServerFormatDataRequest = clipboard_server_request;
        clip->ServerFormatDataResponse = clipboard_server_data;
        clip->ServerFileContentsRequest = clipboard_file_request;
        return;
    }
    if (strcmp(event->name, DISP_DVC_CHANNEL_NAME) == 0) {
        RdpBridge* bridge = bridge_of(ctx);
        EnterCriticalSection(&bridge->graphics_lock);
        bridge->disp = event->pInterface;
        bridge->disp->custom = bridge;
        bridge->disp->DisplayControlCaps = display_caps;
        bridge->disp_ready = FALSE;
        bridge->sent_width = bridge->sent_height = 0;
        LeaveCriticalSection(&bridge->graphics_lock);
        return;
    }
    if (strcmp(event->name, RDPGFX_DVC_CHANNEL_NAME) != 0) return;
    RdpBridge* bridge = bridge_of(ctx);
    EnterCriticalSection(&bridge->graphics_lock);
    RdpgfxClientContext* gfx = event->pInterface;
    if (!ctx->gdi || !gdi_graphics_pipeline_init(ctx->gdi, gfx)) {
        freerdp_set_last_error(ctx, FREERDP_ERROR_CONNECT_FAILED);
        LeaveCriticalSection(&bridge->graphics_lock);
        return;
    }
    bridge->gfx_start = gfx->StartFrame;
    bridge->gfx_end = gfx->EndFrame;
    bridge->gfx_command = gfx->SurfaceCommand;
    gfx->StartFrame = gfx_start_frame;
    gfx->EndFrame = gfx_end_frame;
    gfx->SurfaceCommand = gfx_surface_command;
    bridge->gfx = gfx;
    LeaveCriticalSection(&bridge->graphics_lock);
}
static void channel_disconnected(void* context, const ChannelDisconnectedEventArgs* event) {
    rdpContext* ctx = context;
    RdpBridge* bridge = bridge_of(ctx);
    if (strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME) == 0) {
        if (bridge->remote_files) {
            BOOL detached = cliprdr_file_context_uninit(bridge->remote_files, bridge->clipboard);
            (void)detached;
            cliprdr_file_context_free(bridge->remote_files);
            bridge->files_callback(bridge->opaque, "");
            bridge->remote_files = NULL;
            if (bridge->clipboard_mount_reserved) {
                atomic_store(&clipboard_mount_in_use, FALSE);
                bridge->clipboard_mount_reserved = FALSE;
            }
        }
        if (bridge->remote_clipboard) ClipboardDestroy(bridge->remote_clipboard);
        bridge->remote_clipboard = NULL;
        bridge->clipboard = NULL;
        bridge->clipboard_ready = FALSE;
        bridge->requested_format = bridge->offered_format = 0;
        bridge->clipboard_flags = 0;
        EnterCriticalSection(&bridge->clipboard_lock);
        clipboard_clear_files(bridge);
        LeaveCriticalSection(&bridge->clipboard_lock);
    }
    EnterCriticalSection(&bridge->graphics_lock);
    if (strcmp(event->name, DISP_DVC_CHANNEL_NAME) == 0) { bridge->disp = NULL; bridge->layout_retry_at = 0; bridge->disp_ready = FALSE; }
    if (strcmp(event->name, RDPGFX_DVC_CHANNEL_NAME) == 0 && bridge->gfx) {
        if (ctx->gdi) gdi_graphics_pipeline_uninit(ctx->gdi, bridge->gfx);
        bridge->gfx = NULL;
    }
    LeaveCriticalSection(&bridge->graphics_lock);
}
static BOOL pre_connect(freerdp* instance) {
    rdpContext* ctx = instance->context;
    if (atomic_load(&bridge_of(ctx)->cancelled)) return FALSE;
    if (PubSub_SubscribeChannelConnected(ctx->pubSub, channel_connected) < 0) return FALSE;
    if (PubSub_SubscribeChannelDisconnected(ctx->pubSub, channel_disconnected) < 0) return FALSE;
    return TRUE;
}
static BOOL load_channels(freerdp* instance) {
    rdpContext* ctx = instance->context;
    /* Core recreates the channel manager after PreConnect. Load only here. */
    if (!freerdp_settings_set_bool(ctx->settings, FreeRDP_AudioPlayback, FALSE) ||
        !freerdp_settings_set_bool(ctx->settings, FreeRDP_SupportVideoOptimized, FALSE) ||
        !freerdp_settings_set_bool(ctx->settings, FreeRDP_SupportGeometryTracking, FALSE) ||
        !freerdp_settings_set_bool(ctx->settings, FreeRDP_SupportDisplayControl, TRUE)) return FALSE;
    if (bridge_of(ctx)->audio_playback) {
        unsigned long latency = 150;
        const char* override = getenv("RDP_MANAGER_AUDIO_LATENCY_MS");
        if (override && *override) {
            char* end = NULL;
            unsigned long candidate = strtoul(override, &end, 10);
            if (end != override && *end == '\0' && candidate <= 2000)
                latency = candidate;
        }
        /* Give RDPSND room for packets that arrive in bursts and set the PulseAudio target. */
        char latency_arg[32];
        snprintf(latency_arg, sizeof(latency_arg), "latency:%lu", latency);
        const char* const sound[] = { "rdpsnd", "sys:pulse", latency_arg };
        if (!freerdp_client_add_static_channel(ctx->settings, ARRAYSIZE(sound), sound) ||
            !freerdp_client_add_dynamic_channel(ctx->settings, ARRAYSIZE(sound), sound)) return FALSE;
    }
    if (!freerdp_client_load_addins(ctx->channels, ctx->settings)) return FALSE;
    if (getenv("RDP_MANAGER_TRACE_MICROPHONE"))
        fprintf(stderr, "[rdp-mic] Audio capture advertised: %d\n",
            freerdp_settings_get_bool(ctx->settings, FreeRDP_AudioCapture));
    bridge_of(ctx)->channel_loads++;
    return TRUE;
}
static BOOL surface_marker(rdpContext* ctx, const SURFACE_FRAME_MARKER* marker) {
    RdpBridge* b = bridge_of(ctx);
    if (b->surface_marker && !b->surface_marker(ctx, marker)) return FALSE;
    b->surface_frame_open = marker->frameAction == SURFACECMD_FRAMEACTION_BEGIN;
    if (!b->surface_frame_open) { b->complete_frames++; return publish_frame(b, TRUE) != 0; }
    return TRUE;
}
static BOOL order_marker(rdpContext* ctx, const FRAME_MARKER_ORDER* marker) {
    RdpBridge* b = bridge_of(ctx);
    if (b->order_marker && !b->order_marker(ctx, marker)) return FALSE;
    b->order_frame_open = marker->action == FRAME_START;
    if (!b->order_frame_open) { b->complete_frames++; return publish_frame(b, TRUE) != 0; }
    return TRUE;
}

static BOOL begin_paint(rdpContext* ctx) {
    if (!ctx->gdi || !ctx->gdi->primary || !ctx->gdi->primary->hdc ||
        !ctx->gdi->primary->hdc->hwnd || !ctx->gdi->primary->hdc->hwnd->invalid) return FALSE;
    ctx->gdi->primary->hdc->hwnd->invalid->null = TRUE;
    return TRUE;
}
static BOOL end_paint(rdpContext* ctx) {
    RdpBridge* bridge = bridge_of(ctx);
    rdpGdi* gdi = ctx->gdi;
    if (!gdi || atomic_load(&bridge->cancelled)) return FALSE;
    if (gdi->primary->hdc->hwnd->invalid->null) return TRUE;
    atomic_fetch_add(&bridge->paints, 1);
    atomic_store(&bridge->frame_dirty, 1);
    return TRUE;
}
static BOOL desktop_resize(rdpContext* ctx) {
    const UINT32 w = freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopWidth);
    const UINT32 h = freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopHeight);
    if (!w || !h || w > 8192 || h > 8192 || (UINT64)w * h > 16777216) return FALSE;
    if(!gdi_resize(ctx->gdi,w,h))return FALSE;
    memset(ctx->gdi->primary_buffer,0,(size_t)ctx->gdi->stride*ctx->gdi->height);
    return TRUE;
}
/* Initial frontend uses GTK's local cursor; protocol cursor updates are acknowledged. */
static BOOL pointer_position(rdpContext* c,const POINTER_POSITION_UPDATE* p){(void)c;(void)p;return TRUE;}
static BOOL pointer_system(rdpContext* c,const POINTER_SYSTEM_UPDATE* p){(void)c;(void)p;return TRUE;}
static BOOL pointer_color(rdpContext* c,const POINTER_COLOR_UPDATE* p){(void)c;(void)p;return TRUE;}
static BOOL pointer_new(rdpContext* c,const POINTER_NEW_UPDATE* p){(void)c;(void)p;return TRUE;}
static BOOL pointer_cached(rdpContext* c,const POINTER_CACHED_UPDATE* p){(void)c;(void)p;return TRUE;}
static BOOL surface_bits(rdpContext* ctx, const SURFACE_BITS_COMMAND* cmd) {
    RdpBridge* b = bridge_of(ctx);
    UINT32 codec = cmd->bmp.codecID;
    b->last_codec = codec;
    b->classic_codec = codec == 0 ? 3 :
        codec == freerdp_settings_get_uint32(ctx->settings, FreeRDP_RemoteFxCodecId) ? 1 :
        codec == freerdp_settings_get_uint32(ctx->settings, FreeRDP_NSCodecId) ? 2 : 4;
    return b->surface_bits(ctx, cmd);
}
static BOOL bitmap_update(rdpContext* ctx, const BITMAP_UPDATE* update) {
    RdpBridge* b = bridge_of(ctx);
    b->classic_codec = 0; b->last_codec = 0;
    return b->bitmap_update(ctx, update);
}
static BOOL post_connect(freerdp* instance) {
    const UINT32 w=freerdp_settings_get_uint32(instance->context->settings,FreeRDP_DesktopWidth);
    const UINT32 h=freerdp_settings_get_uint32(instance->context->settings,FreeRDP_DesktopHeight);
    if(!w||!h||w>8192||h>8192||(UINT64)w*h>16777216)return FALSE;
    if (!gdi_init(instance, PIXEL_FORMAT_BGRX32)) return FALSE;
    RdpBridge* bridge = bridge_of(instance->context);
    bridge->gdi_ready = 1;
    memset(instance->context->gdi->primary_buffer,0,(size_t)instance->context->gdi->stride*instance->context->gdi->height);
    instance->context->update->BeginPaint = begin_paint;
    instance->context->update->EndPaint = end_paint;
    instance->context->update->DesktopResize = desktop_resize;
    bridge->surface_bits = instance->context->update->SurfaceBits;
    bridge->bitmap_update = instance->context->update->BitmapUpdate;
    instance->context->update->SurfaceBits = surface_bits;
    instance->context->update->BitmapUpdate = bitmap_update;
    bridge->surface_marker = instance->context->update->SurfaceFrameMarker;
    bridge->order_marker = instance->context->update->altsec->FrameMarker;
    instance->context->update->SurfaceFrameMarker = surface_marker;
    instance->context->update->altsec->FrameMarker = order_marker;
    instance->context->update->pointer->PointerPosition=pointer_position;
    instance->context->update->pointer->PointerSystem=pointer_system;
    instance->context->update->pointer->PointerColor=pointer_color;
    instance->context->update->pointer->PointerNew=pointer_new;
    instance->context->update->pointer->PointerCached=pointer_cached;
    return TRUE;
}
static void post_disconnect(freerdp* instance) {
    RdpBridge* bridge = bridge_of(instance->context);
    if (bridge->clipboard) {
        ChannelDisconnectedEventArgs clipboard_event = { .name = CLIPRDR_SVC_CHANNEL_NAME };
        channel_disconnected(instance->context, &clipboard_event);
    }
    PubSub_UnsubscribeChannelConnected(instance->context->pubSub, channel_connected);
    PubSub_UnsubscribeChannelDisconnected(instance->context->pubSub, channel_disconnected);
    EnterCriticalSection(&bridge->graphics_lock);
    if (bridge->gfx && instance->context->gdi) {
        gdi_graphics_pipeline_uninit(instance->context->gdi, bridge->gfx);
        bridge->gfx = NULL;
    }
    if (bridge->gdi_ready) { gdi_free(instance); bridge->gdi_ready = 0; }
    LeaveCriticalSection(&bridge->graphics_lock);
}
static BOOL authenticate(freerdp* instance, char** user, char** pass, char** domain, rdp_auth_reason reason) {
    (void)instance; (void)domain; (void)reason;
    /* Credentials were collected in GTK before starting this worker. Never prompt on stdin. */
    return user && *user && pass && *pass;
}
static char* fingerprint(const char* data, DWORD flags) {
    if (!data) return NULL;
    if (!(flags & VERIFY_CERT_FLAG_FP_IS_PEM)) {
        size_t size = strlen(data) + 1;
        char* copy = malloc(size);
        if (copy) memcpy(copy, data, size);
        return copy;
    }
    rdpCertificate* cert = freerdp_certificate_new_from_pem(data);
    if (!cert) return NULL;
    char* hash = freerdp_certificate_get_fingerprint_by_hash(cert, "sha256");
    freerdp_certificate_free(cert);
    return hash;
}
static DWORD verify_certificate(freerdp* instance, const char* host, UINT16 port,
    const char* common, const char* subject, const char* issuer, const char* data, DWORD flags) {
    RdpBridge* bridge = bridge_of(instance->context);
    char* hash = fingerprint(data, flags);
    if (!hash) return 0;
    const int kind = (flags & VERIFY_CERT_FLAG_GATEWAY) ? RDP_CERT_GATEWAY : 0;
    const int accepted = bridge->certificate(bridge->opaque, kind, host, port, common, subject, issuer, hash, "");
    free(hash);
    return accepted == 2 ? 1 : (accepted == 1 ? 2 : 0); /* FreeRDP: 1 save host/port trust, 2 session-only */
}
static DWORD verify_changed_certificate(freerdp* instance, const char* host, UINT16 port,
    const char* common, const char* subject, const char* issuer, const char* data,
    const char* old_subject, const char* old_issuer, const char* old_data, DWORD flags) {
    (void)old_subject; (void)old_issuer;
    RdpBridge* bridge = bridge_of(instance->context);
    char* hash = fingerprint(data, flags);
    char* old_hash = fingerprint(old_data, flags);
    const int kind = (flags & VERIFY_CERT_FLAG_GATEWAY) ? RDP_CERT_GATEWAY : 0;
    const int accepted = hash && old_hash
        ? bridge->certificate(bridge->opaque, kind | RDP_CERT_CHANGED, host, port, common, subject, issuer, hash, old_hash)
        : 0;
    free(hash); free(old_hash);
    return accepted == 2 ? 1 : 0; /* Replace saved trust only on explicit approval. */
}

RdpBridge* rdp_manager_new(const char* host, uint16_t port, const char* user,
    const char* password, const char* domain, const char* shared_folder, int smartcards, int printers, int audio_playback, int microphone, int legacy_rdp,
    const char* gateway_host, uint16_t gateway_port,
    const char* gateway_user, const char* gateway_domain, const char* gateway_password, uint32_t width, uint32_t height, uint32_t desktop_scale,
    uint32_t keyboard_layout, uint32_t quality, int allow_hw, void* opaque, RdpFrame frame, RdpCertificate certificate, RdpClipboard clipboard) {
    if (!host || !user || !password || !domain || !shared_folder || !frame || !certificate || !port ||
        !clipboard || !gateway_host || (*gateway_host && !gateway_port) || desktop_scale < 100 || desktop_scale > 500 || !width || !height || width > 8192 || height > 8192 || (uint64_t)width * height > 16777216) return NULL;
    RdpBridge* bridge = calloc(1, sizeof(*bridge));
    if (!bridge) return NULL;
    atomic_init(&bridge->cancelled, 0);
    atomic_init(&bridge->connected, 0);
    atomic_init(&bridge->frame_dirty, 0);
    atomic_init(&bridge->paints, 0);
    atomic_init(&bridge->clipboard_ready, FALSE);
    atomic_init(&bridge->clipboard_flags, 0);
    atomic_init(&bridge->clipboard_bytes, 0);
    atomic_init(&bridge->clipboard_complete, FALSE);
    atomic_init(&bridge->input_wakes, 0);
    atomic_init(&bridge->input_scans, 0);
    atomic_init(&bridge->input_unicode, 0);
    InitializeCriticalSection(&bridge->graphics_lock);
    InitializeCriticalSection(&bridge->clipboard_lock);
    bridge->opaque = opaque; bridge->frame = frame; bridge->certificate = certificate; bridge->clipboard_callback = clipboard;
    bridge->instance = freerdp_new();
    if (!bridge->instance) { DeleteCriticalSection(&bridge->clipboard_lock); DeleteCriticalSection(&bridge->graphics_lock); free(bridge); return NULL; }
    freerdp* instance = bridge->instance;
    instance->ContextSize = sizeof(BridgeContext);
    if (!freerdp_context_new(instance)) { freerdp_free(instance); DeleteCriticalSection(&bridge->clipboard_lock); DeleteCriticalSection(&bridge->graphics_lock); free(bridge); return NULL; }
    ((BridgeContext*)instance->context)->bridge = bridge;
    instance->PostConnect = post_connect;
    instance->PreConnect = pre_connect;
    instance->LoadChannels = load_channels;
    instance->PostDisconnect = post_disconnect;
    instance->AuthenticateEx = authenticate;
    instance->VerifyCertificateEx = verify_certificate;
    instance->VerifyChangedCertificateEx = verify_changed_certificate;
    bridge->input_event = CreateEvent(NULL, TRUE, FALSE, NULL);
    if (!bridge->input_event) goto fail;
    rdpSettings* settings = instance->context->settings;
#define SET_STRING(key, value) if (!freerdp_settings_set_string(settings, key, value)) goto fail
#define SET_BOOL(key, value) if (!freerdp_settings_set_bool(settings, key, value)) goto fail
#define SET_UINT(key, value) if (!freerdp_settings_set_uint32(settings, key, value)) goto fail
    SET_STRING(FreeRDP_ServerHostname, host);
    SET_STRING(FreeRDP_Username, user);
    SET_STRING(FreeRDP_Password, password);
    SET_STRING(FreeRDP_Domain, domain);
    SET_UINT(FreeRDP_ServerPort, port);
    if (*gateway_host) {
        SET_STRING(FreeRDP_GatewayHostname, gateway_host);
        SET_UINT(FreeRDP_GatewayPort, gateway_port);
        SET_BOOL(FreeRDP_GatewayUseSameCredentials, !*gateway_user);
        /* RDG authenticates before the desktop. FreeRDP checks these fields
         * before syncing credentials and we have no interactive auth callback. */
        SET_STRING(FreeRDP_GatewayUsername, *gateway_user ? gateway_user : user);
        SET_STRING(FreeRDP_GatewayDomain, *gateway_user ? gateway_domain : domain);
        SET_STRING(FreeRDP_GatewayPassword, *gateway_user ? gateway_password : password);
        if (!freerdp_set_gateway_usage_method(settings, TSC_PROXY_MODE_DIRECT)) goto fail;
    }
    SET_UINT(FreeRDP_DesktopWidth, width);
    SET_UINT(FreeRDP_DesktopHeight, height);
    SET_UINT(FreeRDP_DesktopPhysicalWidth, physical_mm(width, desktop_scale));
    SET_UINT(FreeRDP_DesktopPhysicalHeight, physical_mm(height, desktop_scale));
    SET_UINT(FreeRDP_DesktopScaleFactor, desktop_scale);
    SET_UINT(FreeRDP_DeviceScaleFactor, device_scale(desktop_scale));
    SET_UINT(FreeRDP_ColorDepth, 32);
    SET_UINT(FreeRDP_KeyboardLayout, keyboard_layout);
    SET_UINT(FreeRDP_KeyboardType, 4);
    SET_UINT(FreeRDP_KeyboardSubType, 0);
    SET_UINT(FreeRDP_KeyboardFunctionKey, 12);
    SET_UINT(FreeRDP_TcpConnectTimeout, 10000);
    /* Explicit /sec:rdp only. Never fall back after a TLS or NLA failure. */
    SET_BOOL(FreeRDP_TlsSecurity, !legacy_rdp);
    SET_BOOL(FreeRDP_NlaSecurity, !legacy_rdp);
    SET_BOOL(FreeRDP_RdpSecurity, legacy_rdp);
    if (legacy_rdp) {
        SET_BOOL(FreeRDP_ExtSecurity, FALSE);
        SET_BOOL(FreeRDP_AadSecurity, FALSE);
        SET_BOOL(FreeRDP_UseRdpSecurityLayer, TRUE);
    }
    SET_BOOL(FreeRDP_IgnoreCertificate, FALSE);
    SET_BOOL(FreeRDP_AutoAcceptCertificate, FALSE);
    SET_BOOL(FreeRDP_AutoDenyCertificate, FALSE);
    SET_BOOL(FreeRDP_CertificateCallbackPreferPEM, TRUE);
    SET_BOOL(FreeRDP_SupportGraphicsPipeline, quality != 3);
    /* Capability 8.1 advertises AVC420. In the AVC444 preset omit it, while
       keeping version 8 and 10+ so a server can choose a non-AVC fallback. */
    SET_UINT(FreeRDP_GfxCapsFilter, quality == 4 ? (1u << 1) : 0);
    const char* build = freerdp_get_build_config();
    const BOOL h264 = quality != 1 && quality != 3 && build && strstr(build, "WITH_GFX_H264=ON");
    const char* decoder_mode = getenv("RDP_MANAGER_H264_DECODER");
    const BOOL hw_request = allow_hw && quality != 2 && h264 && strstr(build, "WITH_FFMPEG_HWACCEL=ON") &&
        (!decoder_mode || strcmp(decoder_mode, "software") != 0);
    /* GDI initialization stays ours; FreeRDP uses this setting to request GPU H264.
       The framebuffer still passes through CPU memory, not a zero-copy renderer. */
    SET_BOOL(FreeRDP_SoftwareGdi, !hw_request);
    SET_BOOL(FreeRDP_GfxH264, h264);
    SET_BOOL(FreeRDP_GfxAVC444, h264);
    SET_BOOL(FreeRDP_GfxAVC444v2, h264);
    SET_BOOL(FreeRDP_GfxProgressive, TRUE);
    SET_BOOL(FreeRDP_AltSecFrameMarkerSupport, TRUE);
    SET_BOOL(FreeRDP_FrameMarkerCommandEnabled, TRUE);
    SET_BOOL(FreeRDP_AudioPlayback, FALSE);
    /* Include microphone setup in the settings FreeRDP saves for redirection. */
    const BOOL pulse_supported = build && strstr(build, "WITH_PULSE=ON");
    bridge->audio_playback = audio_playback && pulse_supported;
    const BOOL mic_enabled = microphone && pulse_supported;
    SET_BOOL(FreeRDP_AudioCapture, mic_enabled);
    if (mic_enabled) {
        const char* const input[] = { "audin", "sys:pulse" };
        if (!freerdp_client_add_dynamic_channel(settings, ARRAYSIZE(input), input)) goto fail;
    } else if (microphone) {
        fprintf(stderr, "[rdp-mic] Microphone requires FreeRDP with PulseAudio support.\n");
    }
    SET_BOOL(FreeRDP_RedirectDrives, FALSE);
    if (shared_folder[0]) {
        const char* const params[] = { "drive", "RDP-Share", shared_folder };
        if (!freerdp_client_add_device_channel(settings, 3, params)) goto fail;
    }
    SET_BOOL(FreeRDP_RedirectSmartCards, FALSE);
    SET_BOOL(FreeRDP_RedirectPrinters, FALSE);
    if (smartcards) {
        const char* const params[] = { "smartcard" };
        if (!freerdp_client_add_device_channel(settings, 1, params)) goto fail;
    }
    if (printers) {
        const char* const params[] = { "printer" };
        if (!freerdp_client_add_device_channel(settings, 1, params)) goto fail;
    }
    SET_BOOL(FreeRDP_RemoteFxCodec, quality != 3);
    SET_BOOL(FreeRDP_NSCodec, quality != 3);
    if (quality == 3) {
        SET_BOOL(FreeRDP_RemoteFxImageCodec, FALSE);
        SET_BOOL(FreeRDP_JpegCodec, FALSE);
        SET_UINT(FreeRDP_BitmapCacheV3CodecId, 0);
    }
    SET_BOOL(FreeRDP_RedirectClipboard, TRUE);
    SET_BOOL(FreeRDP_DynamicResolutionUpdate, TRUE);
    SET_BOOL(FreeRDP_DesktopResize, TRUE);
    SET_BOOL(FreeRDP_AsyncUpdate, FALSE);
    SET_BOOL(FreeRDP_AsyncChannels, FALSE);
    SET_BOOL(FreeRDP_BitmapCachePersistEnabled, FALSE);
    SET_BOOL(FreeRDP_TransportDump, FALSE);
    return bridge;
fail:
    rdp_manager_free(bridge);
    return NULL;
}
int rdp_manager_connect(RdpBridge* bridge) {
    if (atomic_load(&bridge->cancelled)) return 0;
    int result = freerdp_connect(bridge->instance) ? 1 : 0;
    atomic_store(&bridge->connected, result);
    return result;
}
/* FreeRDP stores the received General Capability Set without its header.
 * OsMajorType in the merged settings describes the local client instead. */
int rdp_manager_unix_peer(RdpBridge* bridge) {
    const rdpSettings* s = bridge->instance->context->settings;
    const UINT32 general = 1;
    if (freerdp_settings_get_uint32(s, FreeRDP_ReceivedCapabilitiesSize) <= general) return 0;
    const UINT32* sizes = freerdp_settings_get_pointer(s, FreeRDP_ReceivedCapabilityDataSizes);
    BYTE* const* caps = freerdp_settings_get_pointer(s, FreeRDP_ReceivedCapabilityData);
    if (!sizes || !caps || sizes[general] < 4 || !caps[general]) return 0;
    const BYTE* p = caps[general];
    const unsigned major = p[0] | ((unsigned)p[1] << 8);
    if (getenv("RDP_MANAGER_TRACE_GRAPHICS")) fprintf(stderr, "[rdp-display] peer_os=%u\n", major);
    return major == OSMAJORTYPE_UNIX;
}

int rdp_manager_poll(RdpBridge* bridge) {
    rdpContext* ctx = bridge->instance->context;
    if (atomic_load(&bridge->cancelled) || freerdp_shall_disconnect_context(ctx)) return 0;
    send_desktop_size(bridge);
    HANDLE handles[64] = { 0 };
    DWORD count = freerdp_get_event_handles(ctx, handles, 63);
    if (!count) return -1;
    DWORD input_index = count;
    handles[count++] = bridge->input_event;
    /* Do not wait for the next desktop packet or 15 ms timeout per block. */
    EnterCriticalSection(&bridge->clipboard_lock);
    for (size_t i = 0; i < CLIPBOARD_READ_SLOTS && count < ARRAYSIZE(handles); i++)
        if (bridge->clipboard_reads[i].thread) handles[count++] = bridge->clipboard_reads[i].thread;
    LeaveCriticalSection(&bridge->clipboard_lock);
    DWORD result = WaitForMultipleObjects(count, handles, FALSE, 15);
    if (result == WAIT_FAILED) return -1;
    if (result == WAIT_OBJECT_0 + input_index) atomic_fetch_add(&bridge->input_wakes, 1);
    if (result < WAIT_OBJECT_0 + input_index && !freerdp_check_event_handles(ctx)) return 0;
    if (!clipboard_flush_reads(bridge)) return 0;
    return publish_frame(bridge, FALSE);
}
static int publish_frame(RdpBridge* bridge, BOOL boundary) {
    rdpContext* ctx = bridge->instance->context;
    UINT64 now = GetTickCount64();
    EnterCriticalSection(&bridge->graphics_lock);
    RdpgfxClientContext* gfx = bridge->gfx;
    if (gfx) EnterCriticalSection(&gfx->mux);
    int accepted = 2;
    if (atomic_load(&bridge->frame_dirty) && bridge->gdi_ready && !ctx->gdi->inGfxFrame
        && !bridge->surface_frame_open && !bridge->order_frame_open && (boundary || now - bridge->last_frame_ms >= 16)) {
        rdpGdi* gdi = ctx->gdi;
        UINT64 started = winpr_GetTickCount64NS();
        accepted = bridge->frame(bridge->opaque, gdi->primary_buffer,
                                gdi->width, gdi->height, gdi->stride);
        bridge->copy_us += (winpr_GetTickCount64NS() - started) / 1000;
        if (accepted == 1) { bridge->publications++; atomic_store(&bridge->frame_dirty, 0); bridge->last_frame_ms = now; }
    }
    if (gfx) LeaveCriticalSection(&gfx->mux);
    LeaveCriticalSection(&bridge->graphics_lock);
    if (!accepted) return 0;
    return 1;
}
int rdp_manager_input(RdpBridge* bridge, uint32_t kind, uint16_t flags, uint16_t a, uint16_t b) {
    if (atomic_load(&bridge->cancelled)) return 0;
    rdpInput* input = bridge->instance->context->input;
    switch (kind) {
        case 0: {
            atomic_fetch_add(&bridge->input_scans, 1);
            if(!freerdp_input_send_keyboard_event(input,flags,(UINT8)a))return 0;
            bridge->held_keys[(a&0xFF)+((flags&KBD_FLAGS_EXTENDED)?256:0)]=(flags&KBD_FLAGS_RELEASE)?0:1;
            return 1;
        }
        case 1: {
            atomic_fetch_add(&bridge->input_unicode, 1);
            if(!freerdp_input_send_unicode_keyboard_event(input,flags,a))return 0;
            bridge->unicode_down=(flags&KBD_FLAGS_RELEASE)?0:1;bridge->last_unicode=a;return 1;
        }
        case 2: {
            if(!freerdp_input_send_mouse_event(input,flags,a,b))return 0;
            bridge->last_x=a;bridge->last_y=b;
            if(flags&PTR_FLAGS_DOWN)bridge->held_mouse|=flags&0x7000;
            else bridge->held_mouse&=~(flags&0x7000);
            return 1;
        }
        case 3: {
            if(!freerdp_input_send_extended_mouse_event(input,flags,a,b))return 0;
            bridge->last_x=a;bridge->last_y=b;
            if(flags&PTR_XFLAGS_DOWN)bridge->held_extended|=flags&3;
            else bridge->held_extended&=~(flags&3);
            return 1;
        }
        case 4: return freerdp_input_send_keyboard_pause_event(input);
        case 5: return freerdp_input_send_focus_in_event(input, flags);
        case 7: return freerdp_input_send_synchronize_event(input, flags);
        case 6:
            if (flags < 100 || flags > 500 || a < 200 || b < 200 || a > 8192 || b > 8192 || (UINT64)a*b > 16777216) return 1;
            EnterCriticalSection(&bridge->graphics_lock);
            bridge->layout_pending = TRUE;
            bridge->desired_scale = flags;
            bridge->desired_width = a & ~1u; bridge->desired_height = b & ~1u;
            LeaveCriticalSection(&bridge->graphics_lock);
            return 1;
        default: return 0;
    }
}
void rdp_manager_prepare_input(RdpBridge* bridge) { (void)ResetEvent(bridge->input_event); }
void rdp_manager_wake(RdpBridge* bridge) { (void)SetEvent(bridge->input_event); }
void rdp_manager_cancel(RdpBridge* bridge) {
    rdp_manager_wake(bridge);
    atomic_store(&bridge->cancelled, 1);
    /* Active sessions leave the bounded poll loop and release input before disconnect. */
    if (!atomic_load(&bridge->connected))
        (void)freerdp_abort_connect_context(bridge->instance->context);
}
uint32_t rdp_manager_error(RdpBridge* bridge) { return freerdp_get_last_error(bridge->instance->context); }
int rdp_manager_retryable(RdpBridge* bridge, int connected) {
    const UINT32 info = freerdp_error_info(bridge->instance);
    if (info == ERRINFO_PEER_DISCONNECTED) return 1;
    if (info != ERRINFO_SUCCESS && info != ERRINFO_NONE) return 0;
    switch (rdp_manager_error(bridge)) {
        case FREERDP_ERROR_SUCCESS: return connected;
        case FREERDP_ERROR_CONNECT_TRANSPORT_FAILED:
        case FREERDP_ERROR_CONNECT_FAILED:
        case FREERDP_ERROR_DNS_ERROR:
        case FREERDP_ERROR_CONNECT_ACTIVATION_TIMEOUT:
        case FREERDP_ERROR_CONNECT_TARGET_BOOTING:
            return 1;
        default: return 0;
    }
}
const char* rdp_manager_error_name(RdpBridge* bridge) { return freerdp_get_last_error_name(rdp_manager_error(bridge)); }
void rdp_manager_free(RdpBridge* bridge) {
    if (!bridge) return;
    if (bridge->instance) {
        if (bridge->instance->context) {
            rdpInput* input=bridge->instance->context->input;
            if(bridge->gdi_ready&&input&&!freerdp_shall_disconnect_context(bridge->instance->context)){
                for(size_t key=0;key<512;key++)if(bridge->held_keys[key])
                    (void)freerdp_input_send_keyboard_event(input,KBD_FLAGS_RELEASE|(key>=256?KBD_FLAGS_EXTENDED:0),(UINT8)key);
                if(bridge->unicode_down)(void)freerdp_input_send_unicode_keyboard_event(input,KBD_FLAGS_RELEASE,bridge->last_unicode);
                for(UINT16 flag=0x1000;flag<=0x4000;flag<<=1)if(bridge->held_mouse&flag)
                    (void)freerdp_input_send_mouse_event(input,flag,bridge->last_x,bridge->last_y);
                for(UINT16 flag=1;flag<=2;flag<<=1)if(bridge->held_extended&flag)
                    (void)freerdp_input_send_extended_mouse_event(input,flag,bridge->last_x,bridge->last_y);
            }
            (void)freerdp_disconnect(bridge->instance);
            if (bridge->gdi_ready) { gdi_free(bridge->instance); bridge->gdi_ready = 0; }
            char* pass = freerdp_settings_get_string_writable(bridge->instance->context->settings, FreeRDP_Password);
            if (pass) SecureZeroMemory(pass, strlen(pass));
            freerdp_context_free(bridge->instance);
        }
        freerdp_free(bridge->instance);
    }
    if (bridge->input_event) CloseHandle(bridge->input_event);
    if (bridge->clipboard_text) { SecureZeroMemory(bridge->clipboard_text, strlen(bridge->clipboard_text)); free(bridge->clipboard_text); }
    for (size_t i = 0; i < CLIPBOARD_READ_SLOTS; i++) {
        ClipboardRead* read = &bridge->clipboard_reads[i];
        if (!read->thread) continue;
        (void)WaitForSingleObject(read->thread, INFINITE);
        clipboard_release_read(read);
    }
    clipboard_clear_files(bridge);
    DeleteCriticalSection(&bridge->clipboard_lock);
    DeleteCriticalSection(&bridge->graphics_lock);
    free(bridge);
}

const char* rdp_manager_build_config(void) { return freerdp_get_build_config(); }


void rdp_manager_graphics_stats(RdpBridge* bridge, char* output, size_t capacity) {
    EnterCriticalSection(&bridge->graphics_lock);
    RdpgfxClientContext* gfx = bridge->gfx;
    if (gfx) EnterCriticalSection(&gfx->mux);
    rdpSettings* settings = bridge->instance->context->settings;
    const char* classic[] = {"bitmap", "RemoteFX", "NSCodec", "raw-surface", "other-surface"};
    snprintf(output, capacity,
        "mode=%s channel_loads=%u classic_codec=%s codec_id=%u size=%ux%u keyboard_layout=%u paints=%llu frames=%llu copies=%llu copy_us=%llu input_wakes=%llu scans=%llu unicode=%llu hw_requested=%d disp_ready=%d resize_requests=%u rfx=%d nsc=%d",
        bridge->gfx ? "EGFX" : "classic", bridge->channel_loads, bridge->gfx ? "-" : classic[bridge->classic_codec], bridge->last_codec,
        freerdp_settings_get_uint32(settings, FreeRDP_DesktopWidth),
        freerdp_settings_get_uint32(settings, FreeRDP_DesktopHeight),
        freerdp_settings_get_uint32(settings, FreeRDP_KeyboardLayout),
        (unsigned long long)atomic_load(&bridge->paints), (unsigned long long)bridge->complete_frames,
        (unsigned long long)bridge->publications, (unsigned long long)bridge->copy_us, (unsigned long long)atomic_load(&bridge->input_wakes), (unsigned long long)atomic_load(&bridge->input_scans), (unsigned long long)atomic_load(&bridge->input_unicode), !freerdp_settings_get_bool(settings, FreeRDP_SoftwareGdi), bridge->disp_ready, bridge->resize_requests,
        freerdp_settings_get_bool(settings, FreeRDP_RemoteFxCodec),
        freerdp_settings_get_bool(settings, FreeRDP_NSCodec));
    if (gfx) LeaveCriticalSection(&gfx->mux);
    LeaveCriticalSection(&bridge->graphics_lock);
}

uint64_t rdp_manager_clipboard_bytes(const RdpBridge* bridge) {
    return atomic_load(&bridge->clipboard_bytes);
}

int rdp_manager_clipboard_complete(const RdpBridge* bridge) {
    return atomic_load(&bridge->clipboard_complete);
}

int rdp_manager_clipboard_progress(RdpBridge* bridge, uint64_t* sent, uint64_t* total,
                                    int* started, int* failed, uint32_t* count, uint64_t* generation) {
    if (!TryEnterCriticalSection(&bridge->clipboard_lock)) return 0;
    *generation = bridge->clipboard_generation;
    *count = bridge->clipboard_file_count;
    *sent = bridge->clipboard_covered;
    *total = bridge->clipboard_total;
    *started = bridge->clipboard_started;
    *failed = bridge->clipboard_failed;
    LeaveCriticalSection(&bridge->clipboard_lock);
    return 1;
}
