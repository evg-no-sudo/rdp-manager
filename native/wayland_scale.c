#include <wayland-client.h>
#include <string.h>

// The worker owns a separate connection. Never dispatch GTK's event queue here.
typedef struct {
    struct wl_output *output;
    int width, height, rotated, matches;
    const char *connector;
} Output;
typedef struct {
    Output outputs[32];
    unsigned count;
    int fractional;
    const char *connector;
} Probe;

// The Wayland callbacks below have fixed signatures.
#pragma GCC diagnostic ignored "-Wunused-parameter"
static void geometry(void *data, struct wl_output *o, int x, int y, int w, int h,
                     int subpixel, const char *make, const char *model, int transform) {
    ((Output *)data)->rotated = transform & 1;
}
static void mode(void *data, struct wl_output *o, uint32_t flags, int w, int h, int rate) {
    if (flags & WL_OUTPUT_MODE_CURRENT) {
        Output *out = data;
        out->width = w;
        out->height = h;
    }
}
static void name(void *data, struct wl_output *o, const char *value) {
    Output *out = data;
    out->matches = !strcmp(out->connector, value);
}
static void done(void *data, struct wl_output *o) {}
static void scale(void *data, struct wl_output *o, int factor) {}
static void description(void *data, struct wl_output *o, const char *value) {}
static const struct wl_output_listener listener = {geometry, mode, done, scale, name, description};
static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *interface, uint32_t version) {
    Probe *p = data;
    if (!strcmp(interface, "wp_fractional_scale_manager_v1")) p->fractional = 1;
    if (strcmp(interface, "wl_output") || version < 4 || p->count >= 32) return;
    Output *out = &p->outputs[p->count++];
    out->connector = p->connector;
    out->output = wl_registry_bind(registry, id, &wl_output_interface, 4);
    if (out->output) wl_output_add_listener(out->output, &listener, out);
}
static void removed(void *data, struct wl_registry *registry, uint32_t id) {}
static const struct wl_registry_listener globals = {global, removed};

void rdpm_legacy_mode(const char *connector, int *width, int *height) {
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) return;
    Probe p = {.connector = connector};
    struct wl_registry *registry = wl_display_get_registry(display);
    if (registry && wl_registry_add_listener(registry, &globals, &p) == 0 &&
        wl_display_roundtrip(display) >= 0 && !p.fractional && wl_display_roundtrip(display) >= 0) {
        for (unsigned i = 0; i < p.count; i++) {
            Output *out = &p.outputs[i];
            if (!out->matches) continue;
            *width = out->rotated ? out->height : out->width;
            *height = out->rotated ? out->width : out->height;
        }
    }
    for (unsigned i = 0; i < p.count; i++)
        if (p.outputs[i].output) wl_output_destroy(p.outputs[i].output);
    if (registry) wl_registry_destroy(registry);
    wl_display_disconnect(display);
}
