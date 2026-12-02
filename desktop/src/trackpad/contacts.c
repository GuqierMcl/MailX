// Foreground-only Raw Input for Windows Precision Touchpads. WebView2 still
// handles panning, pinch zoom, scroll direction and pixel deltas normally.
#include <windows.h>
#include <commctrl.h>
#include <hidsdi.h>
#include <hidpi.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

enum { Digitizers = 0x0d, Touchpad = 0x05, Finger = 0x22, Tip = 0x42,
       Confidence = 0x47, ContactId = 0x51, ContactCount = 0x54 };
enum { Idle, Tracking, Holding, Blocked };
enum { Cancel, Begin, End, Hold, Resume };

typedef struct {
    void *context;
    void (*event)(void *, int);
    void (*release)(void *);
    int state;
    HANDLE device;
    PHIDP_PREPARSED_DATA descriptor;
    USHORT *fingers;
    ULONG finger_count;
    unsigned remaining, down;
    BOOL palm;
    RAWINPUT *input;
    UINT capacity;
} TouchpadInput;

static void cancel(TouchpadInput *t) {
    if (t->state == Tracking || t->state == Holding) t->event(t->context, Cancel);
    t->state = Idle;
    t->remaining = 0;
}

static void complete_frame(TouchpadInput *t) {
    if (t->palm || t->down > 2) {
        cancel(t);
        t->state = Blocked;
    } else if (t->down == 0) {
        if (t->state == Tracking || t->state == Holding) t->event(t->context, End);
        t->state = Idle;
    } else if (t->down == 2 && t->state != Blocked && t->state != Tracking) {
        t->event(t->context, t->state == Holding ? Resume : Begin);
        t->state = Tracking;
    } else if (t->down == 1 && t->state == Tracking) {
        t->state = Holding;
        t->event(t->context, Hold);
    }
}

static void forget_device(TouchpadInput *t) {
    cancel(t);
    free(t->descriptor);
    free(t->fingers);
    t->descriptor = NULL;
    t->fingers = NULL;
    t->finger_count = 0;
    t->device = NULL;
}

static BOOL select_device(TouchpadInput *t, HANDLE device) {
    UINT size = 0;
    HIDP_CAPS caps;
    if (device == t->device) return t->descriptor != NULL;
    RID_DEVICE_INFO info = {0};
    UINT info_size = info.cbSize = sizeof(info);
    if (GetRawInputDeviceInfoW(device, RIDI_DEVICEINFO, &info, &info_size) == (UINT)-1
        || info.dwType != RIM_TYPEHID || info.hid.usUsagePage != Digitizers || info.hid.usUsage != Touchpad)
        return FALSE;

    forget_device(t);
    if (GetRawInputDeviceInfoW(device, RIDI_PREPARSEDDATA, NULL, &size) == (UINT)-1 || !size)
        return FALSE;
    t->descriptor = malloc(size);
    if (!t->descriptor || GetRawInputDeviceInfoW(device, RIDI_PREPARSEDDATA, t->descriptor, &size) == (UINT)-1
        || HidP_GetCaps(t->descriptor, &caps) != HIDP_STATUS_SUCCESS) goto failed;
    ULONG count = caps.NumberLinkCollectionNodes;
    HIDP_LINK_COLLECTION_NODE *nodes = calloc(count, sizeof(*nodes));
    t->fingers = calloc(count, sizeof(*t->fingers));
    if (nodes && t->fingers && HidP_GetLinkCollectionNodes(nodes, &count, t->descriptor) == HIDP_STATUS_SUCCESS) {
        for (ULONG i = 0; i < count; i++)
            if (nodes[i].LinkUsagePage == Digitizers && nodes[i].LinkUsage == Finger)
                t->fingers[t->finger_count++] = (USHORT)i;
    }
    free(nodes);
    if (!t->finger_count) goto failed;
    t->device = device;
    return TRUE;
failed:
    forget_device(t);
    return FALSE;
}

static void report(TouchpadInput *t, char *data, ULONG size) {
    ULONG count = 0;
    if (HidP_GetUsageValue(HidP_Input, Digitizers, 0, ContactCount, &count, t->descriptor, data, size)
        != HIDP_STATUS_SUCCESS) return;
    // Hybrid descriptors split a frame across reports. Continuations have
    // contact count zero. A lift report still contains the lifted contact ID.
    if (count) {
        if (t->remaining) { cancel(t); t->state = Blocked; }
        t->remaining = count;
        t->down = 0;
        t->palm = FALSE;
    }
    if (!t->remaining) return;
    for (ULONG i = 0; i < t->finger_count && t->remaining; i++) {
        ULONG id;
        USHORT link = t->fingers[i];
        NTSTATUS status = HidP_GetUsageValue(HidP_Input, Digitizers, link, ContactId, &id,
                                              t->descriptor, data, size);
        if (status == HIDP_STATUS_INCOMPATIBLE_REPORT_ID) continue;
        USAGE usages[32];
        ULONG length = sizeof(usages) / sizeof(*usages);
        if (status != HIDP_STATUS_SUCCESS || HidP_GetUsages(HidP_Input, Digitizers, link, usages,
            &length, t->descriptor, data, size) != HIDP_STATUS_SUCCESS) {
            cancel(t);
            t->state = Blocked;
            return;
        }
        BOOL down = FALSE, confident = FALSE;
        for (ULONG j = 0; j < length; j++) {
            if (usages[j] == Tip) down = TRUE;
            if (usages[j] == Confidence) confident = TRUE;
        }
        if (down) {
            t->down++;
            if (!confident) t->palm = TRUE;
        }
        t->remaining--;
    }
    if (!t->remaining) complete_frame(t);
}

static void read_input(TouchpadInput *t, HRAWINPUT handle) {
    UINT size = t->capacity;
    UINT bytes = GetRawInputData(handle, RID_INPUT, t->input, &size, sizeof(RAWINPUTHEADER));
    if (!t->input || (bytes == (UINT)-1 && GetLastError() == ERROR_INSUFFICIENT_BUFFER)) {
        size = 0;
        if (GetRawInputData(handle, RID_INPUT, NULL, &size, sizeof(RAWINPUTHEADER)) != 0 || !size) return;
        RAWINPUT *larger = realloc(t->input, size);
        if (!larger) { cancel(t); return; }
        t->input = larger;
        t->capacity = size;
        bytes = GetRawInputData(handle, RID_INPUT, t->input, &size, sizeof(RAWINPUTHEADER));
    }
    if (bytes == (UINT)-1 || bytes < offsetof(RAWINPUT, data.hid.bRawData)
        || t->input->header.dwType != RIM_TYPEHID || !select_device(t, t->input->header.hDevice)) return;
    RAWHID *hid = &t->input->data.hid;
    if (!hid->dwSizeHid || hid->dwCount > (bytes - offsetof(RAWINPUT, data.hid.bRawData)) / hid->dwSizeHid) {
        cancel(t);
        return;
    }
    for (DWORD i = 0; i < hid->dwCount; i++)
        report(t, (char *)hid->bRawData + (size_t)i * hid->dwSizeHid, hid->dwSizeHid);
}

static LRESULT CALLBACK touchpad_proc(HWND hwnd, UINT message, WPARAM w, LPARAM l,
                                      UINT_PTR id, DWORD_PTR ref) {
    TouchpadInput *t = (TouchpadInput *)ref;
    if (message == WM_INPUT && GET_RAWINPUT_CODE_WPARAM(w) == RIM_INPUT && GetForegroundWindow() == hwnd) {
        read_input(t, (HRAWINPUT)l);
    } else if (message == WM_INPUT_DEVICE_CHANGE && w == GIDC_REMOVAL && (HANDLE)l == t->device) {
        forget_device(t);
    } else if ((message == WM_ACTIVATE && LOWORD(w) == WA_INACTIVE) || message == WM_CANCELMODE) {
        cancel(t);
    } else if (message == WM_NCDESTROY) {
        RemoveWindowSubclass(hwnd, touchpad_proc, id);
        // Registrations targeting a destroyed HWND are dropped by Windows.
        free(t->descriptor);
        free(t->fingers);
        free(t->input);
        t->release(t->context);
        free(t);
    }
    return DefSubclassProc(hwnd, message, w, l);
}

// One registration per main HWND. No background sink, keyboard, or mouse registration.
int mailx_attach_touchpad(HWND hwnd, void *context, void (*event)(void *, int), void (*release)(void *)) {
    TouchpadInput *t = calloc(1, sizeof(*t));
    if (!t) return 0;
    t->context = context;
    t->event = event;
    t->release = release;
    const UINT_PTR id = (UINT_PTR)touchpad_proc;
    RAWINPUTDEVICE touchpad = {Digitizers, Touchpad, RIDEV_DEVNOTIFY, hwnd};
    if (!SetWindowSubclass(hwnd, touchpad_proc, id, (DWORD_PTR)t)) { free(t); return 0; }
    if (!RegisterRawInputDevices(&touchpad, 1, sizeof(touchpad))) {
        RemoveWindowSubclass(hwnd, touchpad_proc, id);
        free(t);
        return 0;
    }
    return 1;
}
