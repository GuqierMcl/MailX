// Run scripts\test-windows-touchpad.cmd to replay synthetic HID reports with MSVC.
#include <windows.h>
#include <hidsdi.h>
#include <hidpi.h>
#include <assert.h>
#include <stdio.h>

// Stub only the two HID descriptor lookups; replay uses the production report
// decoder, frame assembly, contact state and callback path.
#define HidP_GetUsageValue test_value
#define HidP_GetUsages test_usages
static NTSTATUS test_value(HIDP_REPORT_TYPE, USAGE, USHORT, USAGE, PULONG, PHIDP_PREPARSED_DATA, PCHAR, ULONG);
static NTSTATUS test_usages(HIDP_REPORT_TYPE, USAGE, USHORT, PUSAGE, PULONG, PHIDP_PREPARSED_DATA, PCHAR, ULONG);
#include "contacts.c"
#undef HidP_GetUsageValue
#undef HidP_GetUsages

static NTSTATUS test_value(HIDP_REPORT_TYPE type, USAGE page, USHORT link, USAGE usage, PULONG out,
                          PHIDP_PREPARSED_DATA caps, PCHAR data, ULONG size) {
    assert(size == 3 && page == Digitizers);
    *out = usage == ContactCount ? (unsigned char)data[0] : link;
    return HIDP_STATUS_SUCCESS;
}
static NTSTATUS test_usages(HIDP_REPORT_TYPE type, USAGE page, USHORT link, PUSAGE out, PULONG length,
                           PHIDP_PREPARSED_DATA caps, PCHAR data, ULONG size) {
    assert(link >= 1 && link <= 2 && *length >= 2);
    char flags = data[link];
    *length = 0;
    if (flags & 1) out[(*length)++] = Tip;
    if (flags & 2) out[(*length)++] = Confidence;
    return HIDP_STATUS_SUCCESS;
}

typedef struct { int phases[16], count, released; } Trace;
static void record(void *context, int phase) {
    Trace *trace = context;
    assert(trace->count < 16);
    trace->phases[trace->count++] = phase;
}
static void released(void *context) { ((Trace *)context)->released++; }
static void replay_report(TouchpadInput *t, char count, char first, char second) {
    char data[] = {count, first, second};
    report(t, data, sizeof(data));
}

int main(void) {
    Trace trace = {0};
    USHORT slots[] = {1, 2};
    TouchpadInput t = {0};
    t.context = &trace; t.event = record; t.fingers = slots; t.finger_count = 2;
    replay_report(&t, 2, 3, 3); replay_report(&t, 2, 3, 3);
    assert(trace.count == 1 && trace.phases[0] == Begin);
    Sleep(1050);
    assert(trace.count == 1);
    replay_report(&t, 2, 3, 0); replay_report(&t, 1, 3, 0);
    assert(trace.count == 2 && trace.phases[1] == Hold);
    replay_report(&t, 2, 3, 3); replay_report(&t, 2, 0, 0); replay_report(&t, 0, 0, 0);
    assert(trace.count == 4 && trace.phases[2] == Resume && trace.phases[3] == End);
    // Hybrid mode carries the second finger in a continuation report.
    t.finger_count = 1;
    replay_report(&t, 2, 3, 0); assert(trace.count == 4);
    replay_report(&t, 0, 3, 0); assert(trace.count == 5 && trace.phases[4] == Begin);
    replay_report(&t, 3, 3, 0); replay_report(&t, 0, 3, 0); replay_report(&t, 0, 3, 0);
    assert(trace.count == 6 && trace.phases[5] == Cancel);
    replay_report(&t, 2, 3, 0); replay_report(&t, 0, 3, 0); replay_report(&t, 1, 0, 0);
    assert(trace.count == 6);
    replay_report(&t, 2, 3, 0); replay_report(&t, 0, 1, 0); replay_report(&t, 2, 0, 0); replay_report(&t, 0, 0, 0);
    assert(trace.count == 6); // Non-confident palm never arms.
    HWND hwnd = CreateWindowExW(0, L"STATIC", L"Touchpad QA", WS_OVERLAPPEDWINDOW,
                               0, 0, 100, 100, NULL, NULL, GetModuleHandleW(NULL), NULL);
    assert(hwnd && mailx_attach_touchpad(hwnd, &trace, record, released));
    assert(DestroyWindow(hwnd));
    assert(trace.released == 1);
    puts("Native contact replay, HID registration and HWND teardown passed");
    return 0;
}
