#include <dlfcn.h>
#include <stdbool.h>

// GTK4 doesn't expose global window coordinates. Resolve the optional X11
// backend at runtime so a Wayland-only build of GTK still works.
typedef unsigned long Xid;
bool rdpm_x11_position(void *display, void *surface, bool restore, int *x, int *y)
{
    void *(*xdisplay)(void *) = dlsym(RTLD_DEFAULT, "gdk_x11_display_get_xdisplay");
    Xid (*xid)(void *) = dlsym(RTLD_DEFAULT, "gdk_x11_surface_get_xid");
    if (!xdisplay || !xid)
        return false;
    void *d = xdisplay(display);
    Xid w = xid(surface);
    if (!d || !w)
        return false;
    if (restore) {
        int (*move)(void *, Xid, int, int) = dlsym(RTLD_DEFAULT, "XMoveWindow");
        return move && move(d, w, *x, *y);
    }
    Xid (*root)(void *) = dlsym(RTLD_DEFAULT, "XDefaultRootWindow");
    int (*translate)(void *, Xid, Xid, int, int, int *, int *, Xid *) =
        dlsym(RTLD_DEFAULT, "XTranslateCoordinates");
    Xid child;
    return root && translate && translate(d, w, root(d), 0, 0, x, y, &child);
}
